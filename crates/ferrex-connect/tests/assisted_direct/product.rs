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
use http_body_util::Full;
use hyper::{
    Request, Response, StatusCode, body::Incoming, service::service_fn,
};
use hyper_util::rt::TokioIo;
use std::{convert::Infallible, path::Path};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

const FILE_BYTES: usize = 1024 * 1024;

fn file() -> Vec<u8> {
    (0..FILE_BYTES).map(|i| (i % 251) as u8).collect()
}

pub async fn run(name: &str) -> Result<()> {
    let network = Network::new(name, false).await?;
    let output = network.output.clone();
    let (client, server) = tokio::try_join!(
        network.endpoint(&network.client, "client"),
        network.endpoint(&network.server, "server")
    )?;
    let server_id = Uuid::new_v4();
    let cancel = CancellationToken::new();
    let tasks = TaskTracker::new();
    serve(&server, server_id, &cancel, &tasks);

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

        // Lose the direct path. The relay still reaches both ends, but the
        // bridge must report unavailable instead of moving onto it.
        network.cut_direct(true).await?;
        let mut status = bridge.subscribe();
        tokio::time::timeout(
            WAIT,
            status.wait_for(|s| *s == BridgeStatus::Unavailable),
        )
        .await
        .context("lost direct path did not make the bridge unavailable")??;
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
        let body = tokio::time::timeout(DIRECT_PATH_WAIT + WAIT, async {
            anyhow::Ok(http.get(&url).send().await?.error_for_status()?.bytes().await?)
        })
        .await
        .context("reconnect after restoring UDP timed out")??;
        ensure!(body.as_ref() == file().as_slice(), "file corrupted after reconnect");
        println!("PRODUCT: reconnected directly after UDP was restored");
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
    drop((bridge, http, server));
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
) {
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
            children.spawn(async move {
                let Ok(Ok(connection)) = async { anyhow::Ok(incoming.accept_with(config)?.await) }.await else { return };
                let Ok(route) = DirectRoute::establish(connection.clone(), true, DIRECT_PATH_WAIT).await else {
                    connection.close(1u32.into(), b"no direct path");
                    return;
                };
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
                    streams.spawn(async move {
                        let service = service_fn(move |request: Request<Incoming>| {
                            let identity = identity.clone();
                            async move {
                                let body = match request.uri().path() {
                                    "/.well-known/ferrex-connect" => Bytes::from(identity),
                                    "/file" => Bytes::from(file()),
                                    _ => Bytes::new(),
                                };
                                Ok::<_, Infallible>(Response::new(Full::new(body)))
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
}
