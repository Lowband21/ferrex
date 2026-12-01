use super::{
    direct,
    lab::{Network, Pair, WAIT},
};
use anyhow::{Context, Result, ensure};
use patchbay::{LinkCondition, LinkDirection};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

pub async fn run() -> Result<()> {
    let filter = std::env::var("FERREX_ASSISTED_CASE").ok();
    let mut ran = 0;
    let mut failures = Vec::new();
    for name in [
        "holepunch",
        "unavailable",
        "positive-control",
        "cut-buffered",
        "relay-outage",
        "rebind",
        "cancel",
        "http",
        "wrong-key",
        "wrong-uuid",
        "migration-counterexample",
    ] {
        if filter.as_ref().is_some_and(|filter| filter != name) {
            continue;
        }
        ran += 1;
        println!("START {name}");
        match tokio::time::timeout(Duration::from_secs(90), case(name)).await {
            Ok(Ok(())) => println!("PASS {name}"),
            result => {
                let error = match result {
                    Ok(Err(error)) => error,
                    Err(error) => error.into(),
                    _ => unreachable!(),
                };
                eprintln!("FAIL {name}: {error:#}");
                failures.push(name);
            }
        }
    }
    ensure!(ran > 0, "unknown FERREX_ASSISTED_CASE filter: {filter:?}");
    ensure!(failures.is_empty(), "failed cases: {failures:?}");
    if filter
        .as_ref()
        .is_none_or(|name| name == "migration-counterexample")
    {
        println!(
            "FEASIBILITY: NO-GO for production relay assistance with Sticky(PathId) alone; the passing migration case reproduces a relayed-data counterexample"
        );
    }
    Ok(())
}
async fn echo(pair: &Pair, cancel: &CancellationToken) -> Result<()> {
    let mut client = direct::open(&pair.client_conn, cancel).await?;
    client.write_all(b"direct request").await?;
    let mut server = direct::accept(&pair.server_conn, cancel).await?;
    let mut bytes = [0; 14];
    server.read_exact(&mut bytes).await?;
    server.write_all(&bytes).await?;
    tokio::time::timeout(WAIT, client.read_exact(&mut bytes)).await??;
    ensure!(&bytes == b"direct request");
    Ok(())
}
async fn case(name: &str) -> Result<()> {
    if ["http", "wrong-key", "wrong-uuid"].contains(&name) {
        return super::http::run(name).await;
    }
    if name == "migration-counterexample" {
        return super::migration::run().await;
    }
    let mut network = Network::new(name, name == "unavailable").await?;
    let mut pair = network.pair().await?;
    let cancel = CancellationToken::new();
    let mut expected_traces = 2;
    match name {
        "unavailable" => {
            ensure!(direct::open(&pair.client_conn, &cancel).await.is_err());
            ensure!(pair.client_conn.stats().frame_tx.stream == 0);
        }
        "positive-control" => {
            echo(&pair, &cancel).await?;
            network.cut_direct(true).await?;
            let (mut send, mut recv) = pair.client_conn.open_bi().await?;
            send.write_all(b"ordinary relay payload").await?;
            let (mut reply, mut request) =
                tokio::time::timeout(WAIT, pair.server_conn.accept_bi())
                    .await??;
            let mut bytes = [0; 22];
            request.read_exact(&mut bytes).await?;
            reply.write_all(&bytes).await?;
            recv.read_exact(&mut bytes).await?;
            ensure!(
                pair.client_audit.relay_streams()? > 0,
                "oracle missed relay fallback"
            );
            ensure!(
                pair.server_audit.relay_streams()? > 0,
                "server oracle missed relay fallback"
            );
        }
        "cut-buffered" => {
            echo(&pair, &cancel).await?;
            let client_progress = Arc::new(AtomicUsize::new(0));
            let server_progress = Arc::new(AtomicUsize::new(0));
            let mut streams = Vec::new();
            for index in 0..4 {
                let mut client =
                    direct::open(&pair.client_conn, &cancel).await?;
                client
                    .write_all(b"start")
                    .await
                    .context(format!("prelude write {index}"))?;
                let mut server =
                    direct::accept(&pair.server_conn, &cancel).await?;
                let mut start = [0; 5];
                server
                    .read_exact(&mut start)
                    .await
                    .context(format!("prelude read {index}"))?;
                streams.push((client, server));
            }
            network
                .client
                .iface("eth0")
                .unwrap()
                .set_condition(
                    LinkCondition::new()
                        .latency_ms(80)
                        .loss_pct(5.0)
                        .rate_kbit(4000),
                    LinkDirection::Both,
                )
                .await?;
            let mut work = Vec::new();
            for (client, server) in streams {
                work.push(tokio::spawn(duplex(
                    client,
                    client_progress.clone(),
                )));
                work.push(tokio::spawn(duplex(
                    server,
                    server_progress.clone(),
                )));
            }
            tokio::time::timeout(WAIT, async {
                while client_progress.load(Ordering::SeqCst) < 32 * 1024
                    || server_progress.load(Ordering::SeqCst) < 32 * 1024
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await?;
            // There is data in both directions, in flight, queued, and unacked.
            println!(
                "cut with client receiving {} and server receiving {} synthetic bytes",
                client_progress.load(Ordering::SeqCst),
                server_progress.load(Ordering::SeqCst)
            );
            ensure!(
                work.iter().all(|task| !task.is_finished()),
                "bulk transfer ended before fault injection"
            );
            network.cut_direct(true).await?;
            // Deliberately do not consume path events during the failure. Stream
            // affinity, not an event task, must keep retransmissions off relays.
            for task in work {
                ensure!(
                    tokio::time::timeout(WAIT, task).await??.is_err(),
                    "transfer unexpectedly completed across cut"
                );
            }
            ensure!(
                pair.client_conn.close_reason().is_none(),
                "relay was not available during direct outage"
            );
            pair.assert_no_relay_data()?;
            network.cut_direct(false).await?;
            let identities = (pair.client.id(), pair.server.id());
            pair.close().await?;
            pair = network.pair().await?;
            expected_traces = 4;
            ensure!(identities == (pair.client.id(), pair.server.id()));
            echo(&pair, &cancel)
                .await
                .context("fresh direct connection after outage")?;
        }
        "relay-outage" => {
            echo(&pair, &cancel).await?;
            network.stop_relay().await?;
            echo(&pair, &cancel)
                .await
                .context("direct transfer after relay outage")?;
        }
        "rebind" => {
            echo(&pair, &cancel).await?;
            let old = direct::direct_path(&pair.client_conn, &cancel).await?;
            network.client_nat.flush_nat_state().await?;
            let replacement = network
                .lab
                .add_router("replacement")
                .ip_support(patchbay::IpSupport::V4Only)
                .nat(patchbay::Nat::Moderate)
                .build()
                .await?;
            network
                .client
                .iface("eth0")
                .unwrap()
                .replug(replacement.id())
                .await?;
            pair.assert_no_relay_data()?;
            let identities = (pair.client.id(), pair.server.id());
            pair.close().await?;
            pair = network.pair().await?;
            expected_traces = 4;
            ensure!(identities == (pair.client.id(), pair.server.id()));
            echo(&pair, &cancel)
                .await
                .context("fresh direct connection after rebind")?;
            println!(
                "reconnected after replacing direct path {old}, preserving both endpoint identities"
            );
        }
        "cancel" => {
            cancel.cancel();
            ensure!(direct::open(&pair.client_conn, &cancel).await.is_err());
            tokio::time::sleep(Duration::from_millis(500)).await;
            ensure!(
                direct::open(&pair.client_conn, &cancel).await.is_err(),
                "cancelled operation revived"
            );
            ensure!(pair.client_conn.stats().frame_tx.stream == 0);
        }
        _ => echo(&pair, &cancel).await?,
    }
    if name != "positive-control" {
        pair.assert_no_relay_data()?;
    }
    pair.close().await?;
    super::qlog::check(
        &network.output,
        name == "positive-control",
        expected_traces,
    )
    .await?;
    network.close().await
}
async fn duplex(
    io: direct::DirectIo,
    progress: Arc<AtomicUsize>,
) -> Result<()> {
    let (mut read, mut write) = tokio::io::split(io);
    let sending = async {
        for _ in 0..128 {
            write.write_all(&[42; 65536]).await?;
        }
        anyhow::Ok(())
    };
    let receiving = async {
        let mut buf = [0; 16384];
        let mut received = 0;
        while received < 8 * 1024 * 1024 {
            let size = read.read(&mut buf).await?;
            ensure!(size > 0, "truncated synthetic stream");
            ensure!(buf[..size].iter().all(|b| *b == 42));
            received += size;
            progress.fetch_add(size, Ordering::SeqCst);
        }
        anyhow::Ok(())
    };
    tokio::try_join!(sending, receiving)?;
    Ok(())
}
