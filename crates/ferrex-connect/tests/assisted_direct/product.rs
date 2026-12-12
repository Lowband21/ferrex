//! The product transport end to end: the real Bridge and the server-side route
//! code, with a version 2 link that names only the relay. The relay must help
//! the ends hole-punch, never carry application data, and a lost direct path
//! must turn into "unavailable" rather than a relayed connection.
use super::lab::{Network, WAIT};
use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use ferrex_connect::{
    Bridge, BridgeStatus, ConnectionDescriptor, DirectRoute,
    route::{DIRECT_PATH_WAIT, server_config},
};
use futures_util::{StreamExt, stream};
use http_body_util::{BodyExt, Full, StreamBody, combinators::UnsyncBoxBody};
use hyper::{
    Request, Response, StatusCode,
    body::{Frame, Incoming},
    header,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use std::{
    convert::Infallible,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::sync::Notify;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

const FILE_BYTES: usize = 1024 * 1024;
const PREFIX: usize = 64 * 1024;
const MEDIA: &str = "/api/v1/stream/00aaf432-46ff-4837-9be1-75179510802d";

/// Hold the second frame until the client is on a different network.
/// This prevents the first path from buffering the whole response.
#[derive(Default)]
struct Playback {
    moved: Notify,
    resumed: AtomicUsize,
}

impl Playback {
    fn serve(
        self: Arc<Self>,
        request: &Request<Incoming>,
    ) -> Response<UnsyncBoxBody<Bytes, Infallible>> {
        let tag = format!("\"{}\"", "e".repeat(64));
        let data = Bytes::from(file());
        let response = Response::builder()
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::ETAG, &tag)
            .header(header::CONTENT_TYPE, "video/mp4");
        if let Some(range) = request.headers().get(header::RANGE) {
            let end = FILE_BYTES - 1;
            if range.as_bytes() != format!("bytes={PREFIX}-{end}").as_bytes()
                || request
                    .headers()
                    .get(header::IF_RANGE)
                    .is_none_or(|v| v.as_bytes() != tag.as_bytes())
            {
                return Response::builder()
                    .status(StatusCode::PRECONDITION_FAILED)
                    .body(Full::new(Bytes::new()).boxed_unsync())
                    .unwrap();
            }
            self.resumed.fetch_add(1, Ordering::Relaxed);
            return response
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_LENGTH, FILE_BYTES - PREFIX)
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes {PREFIX}-{end}/{FILE_BYTES}"),
                )
                .body(Full::new(data.slice(PREFIX..)).boxed_unsync())
                .unwrap();
        }
        let first = stream::iter([Ok(Frame::data(data.slice(..PREFIX)))]);
        let last = stream::once(async move {
            self.moved.notified().await;
            Ok(Frame::data(data.slice(PREFIX..)))
        });
        response
            .header(header::CONTENT_LENGTH, FILE_BYTES)
            .body(StreamBody::new(first.chain(last)).boxed_unsync())
            .unwrap()
    }
}

fn file() -> Vec<u8> {
    (0..FILE_BYTES).map(|i| (i % 251) as u8).collect()
}

pub async fn run(name: &str) -> Result<()> {
    let mut network = Network::new(name, false).await?;
    let output = network.output.clone();
    let (client, server) = tokio::try_join!(
        network.product_endpoint(&network.client, "client"),
        network.product_endpoint(&network.server, "server")
    )?;
    let server_id = Uuid::new_v4();
    let cancel = CancellationToken::new();
    let tasks = TaskTracker::new();
    let playback = Arc::new(Playback::default());
    let peer = serve(&server, server_id, &cancel, &tasks, playback.clone());

    // Version 2, relay only: the client has no address for the server at all.
    let descriptor = ConnectionDescriptor::new(
        server_id,
        server.id().to_string(),
        vec![],
        None,
        Some("https://relay.test".into()),
    );
    let bridge = Bridge::with_endpoint_for_lab(descriptor, client).await?;
    let http = reqwest::Client::builder().no_proxy().build()?;
    let url = format!("{}/file", bridge.base_url());
    let outcome = async {
        let body = tokio::time::timeout(WAIT, async {
            anyhow::Ok(http.get(&url).send().await?.error_for_status()?.bytes().await?)
        })
        .await
        .context("hole-punched request timed out")??;
        ensure!(body.as_ref() == file().as_slice(), "file corrupted");
        ensure!(bridge.status() == BridgeStatus::Direct);
        println!("PRODUCT: {FILE_BYTES} bytes over a hole-punched path from a relay-only link");

        // A temporary interruption, including lost data, should recover on
        // the same direct path. Neither end may move the bytes to the relay.
        let first = peer.lock().unwrap().as_ref().unwrap().stable_id();
        network.cut_direct(true).await?;
        let next = async {
            anyhow::Ok(http.get(&url).send().await?.error_for_status()?.bytes().await?)
        };
        tokio::pin!(next);
        ensure!(tokio::time::timeout(std::time::Duration::from_millis(650), &mut next).await.is_err(),
            "delivered while UDP was cut");
        network.cut_direct(false).await?;
        let restored = std::time::Instant::now();
        let body = tokio::time::timeout(WAIT, &mut next).await??;
        ensure!(body.as_ref() == file().as_slice(), "corrupt after transient interruption");
        let old = peer.lock().unwrap().take().context("missing connection")?;
        ensure!(old.stable_id() == first, "brief loss replaced a healthy session");
        println!("PRODUCT: same direct session survived a 650 ms cut, completed 1 MiB in {:?} after restoration", restored.elapsed());

        // Peer restart with a viable network: an interrupted controller can
        // reconnect without waiting for another request or a poll.
        let closed = std::time::Instant::now();
        old.close(0u32.into(), b"fixture restart");
        drop(old);
        tokio::time::timeout(WAIT, async {
            while peer.lock().unwrap().is_none() || bridge.status() != BridgeStatus::Direct {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }).await.context("client did not prepare a new verified direct connection")?;
        let body = tokio::time::timeout(WAIT, async {
            anyhow::Ok(http.get(&url).send().await?.error_for_status()?.bytes().await?)
        }).await??;
        ensure!(body.as_ref() == file().as_slice(), "corrupt after peer close");
        println!("PRODUCT: peer close to new verified 1 MiB in {:?}", closed.elapsed());

        // Lose the direct path. The relay still reaches both ends, but the
        // bridge must report unavailable instead of moving onto it.
        network.cut_direct(true).await?;
        let cut = std::time::Instant::now();
        let mut status = bridge.subscribe();
        tokio::time::timeout(
            WAIT,
            status.wait_for(|s| *s == BridgeStatus::Unavailable),
        )
        .await
        .context("lost direct path did not make the bridge unavailable")??;
        println!("PRODUCT: detected direct path loss in {:?}", cut.elapsed());
        let refused = tokio::time::timeout(
            DIRECT_PATH_WAIT + WAIT,
            http.get(&url).send(),
        )
        .await
        .context("relay-only redial did not finish")??;
        ensure!(
            refused.status() == StatusCode::BAD_GATEWAY,
            "relay-only redial returned {}",
            refused.status()
        );
        ensure!(
            bridge.status() == BridgeStatus::NoDirectRoute,
            "relay-only redial reported {:?}, not NoDirectRoute",
            bridge.status()
        );
        println!("PRODUCT: lost direct path reported unavailable; relay-only redial refused");

        // A restored network supports a fresh hole-punched connection.
        network.cut_direct(false).await?;
        let restored = std::time::Instant::now();
        let body = tokio::time::timeout(DIRECT_PATH_WAIT + WAIT, async {
            anyhow::Ok(http.get(&url).send().await?.error_for_status()?.bytes().await?)
        })
        .await
        .context("reconnect after restoring UDP timed out")??;
        ensure!(body.as_ref() == file().as_slice(), "file corrupted after reconnect");
        println!("PRODUCT: restored UDP to verified 1 MiB in {:?}", restored.elapsed());

        // Move the live client onto a different NAT. Keep the actual bridge
        // and the viewer's original URL. One read must survive the move.
        let replacement = network.lab.add_router("replacement")
            .ip_support(patchbay::IpSupport::V4Only)
            .nat(patchbay::Nat::Moderate)
            .build().await?;
        let mut playing = http.get(format!("{}{MEDIA}", bridge.base_url()))
            .send().await?.error_for_status()?;
        ensure!(playing.content_length() == Some(FILE_BYTES as u64));
        let mut media = Vec::new();
        while media.len() < PREFIX {
            media.extend_from_slice(&playing.chunk().await?.context("short initial read")?);
        }
        ensure!(media.len() == PREFIX);
        // Leave the old router untouched, as on an actual Wi-Fi handoff.
        let before_move = peer.lock().unwrap().as_ref().unwrap().stable_id();
        network.client.iface("eth0").unwrap().replug(replacement.id()).await?;
        let moved = std::time::Instant::now();
        bridge.network_changed();
        playback.moved.notify_one();
        let remaining = tokio::time::timeout(DIRECT_PATH_WAIT + WAIT, playing.bytes())
            .await.context("in-flight playback stalled after switching networks")??;
        media.extend_from_slice(&remaining);
        ensure!(media == file(), "corrupt after network switch");
        ensure!(bridge.status() == BridgeStatus::Direct);
        let preserved = peer.lock().unwrap().as_ref().unwrap().stable_id() == before_move;
        let ranges = playback.resumed.load(Ordering::Relaxed);
        ensure!(ranges == usize::from(!preserved), "unexpected range count {ranges}");
        println!("PRODUCT: switched NAT during 1 MiB playback, completed in {:?} on one HTTP response, original QUIC session={preserved}, verified ranges={ranges}", moved.elapsed());

        // Once established, a quiet client needs neither a reachable relay
        // nor an application heartbeat to retain its direct connection.
        let established = peer.lock().unwrap().as_ref().unwrap().stable_id();
        network.stop_relay().await?;
        for _ in 0..6 {
            bridge.network_changed();
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        tokio::time::sleep(std::time::Duration::from_secs(12)).await;
        let body = tokio::time::timeout(WAIT, async {
            anyhow::Ok(http.get(&url).send().await?.error_for_status()?.bytes().await?)
        }).await.context("idle direct connection stalled after relay loss")??;
        ensure!(body.as_ref() == file().as_slice(), "corrupt after relay loss");
        ensure!(peer.lock().unwrap().as_ref().unwrap().stable_id() == established,
            "idle connection churned after a network hint or relay loss");
        println!("PRODUCT: original direct session served 1 MiB after 12 s quiet without a relay and six network hints");
        anyhow::Ok(())
    }
    .await;
    bridge.close().await;
    cancel.cancel();
    tasks.close();
    tasks.wait().await;
    server.close().await;
    // A qlog closes only once every handle to its connection is gone, including
    // the route the bridge caches and the endpoints themselves.
    drop((bridge, http, server, peer));
    network.close().await?;
    // Every connection attempt, including the refused redial, must be clean.
    let traces = count_traces(&output)?;
    super::qlog::check(&output, false, traces).await?;
    outcome
}

fn count_traces(directory: &Path) -> Result<usize> {
    Ok(std::fs::read_dir(directory)?
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().extension().is_some_and(|e| e == "qlog"))
        .count())
}

/// The server half of the product rule, using the same calls as ferrex-server.
fn serve(
    endpoint: &iroh::Endpoint,
    server_id: Uuid,
    cancel: &CancellationToken,
    tasks: &TaskTracker,
    playback: Arc<Playback>,
) -> std::sync::Arc<std::sync::Mutex<Option<iroh::endpoint::Connection>>> {
    let peer = std::sync::Arc::new(std::sync::Mutex::new(None));
    let observed = peer.clone();
    let endpoint = endpoint.clone();
    let config = server_config(&endpoint, true);
    let identity = serde_json::json!({"version":1,"server_id":server_id,"endpoint_key":endpoint.id().to_string()}).to_string();
    let stop = cancel.clone();
    let children = tasks.clone();
    tasks.spawn(async move {
        loop {
            let incoming = tokio::select! { biased; _ = stop.cancelled() => break, i = endpoint.accept() => match i { Some(i) => i, None => break } };
            let config = config.clone();
            let identity = identity.clone();
            let stop = stop.clone();
            let streams = children.clone();
            let observed = observed.clone();
            let playback = playback.clone();
            children.spawn(async move {
                let Ok(Ok(connection)) = async { anyhow::Ok(incoming.accept_with(config)?.await) }.await else { return };
                let Ok(route) = DirectRoute::establish(connection.clone(), true, DIRECT_PATH_WAIT).await else {
                    connection.close(1u32.into(), b"no direct path");
                    return;
                };
                *observed.lock().unwrap() = Some(connection.clone());
                let watched = route.clone();
                let watch_stop = stop.clone();
                streams.spawn(async move {
                    tokio::select! { biased; _ = watch_stop.cancelled() => {}, _ = watched.close_when_path_lost() => {} }
                });
                loop {
                    let stream = tokio::select! { biased; _ = stop.cancelled() => break, s = route.accept_bi() => s };
                    let Ok((send, recv)) = stream else { break };
                    let identity = identity.clone();
                    let stop = stop.clone();
                    let playback = playback.clone();
                    streams.spawn(async move {
                        let service = service_fn(move |request: Request<Incoming>| {
                            let identity = identity.clone();
                            let playback = playback.clone();
                            async move {
                                let body = match request.uri().path() {
                                    MEDIA => return Ok(playback.serve(&request)),
                                    "/.well-known/ferrex-connect" => Bytes::from(identity),
                                    "/file" => Bytes::from(file()),
                                    _ => Bytes::new(),
                                };
                                Ok::<_, Infallible>(Response::new(Full::new(body).boxed_unsync()))
                            }
                        });
                        tokio::select! {
                            biased;
                            _ = stop.cancelled() => {},
                            _ = hyper::server::conn::http1::Builder::new()
                                .serve_connection(TokioIo::new(tokio::io::join(recv, send)), service) => {},
                        }
                    });
                }
            });
        }
    });
    peer
}
