//! HTTP identity, ranges and upgraded duplex IO all use the same pinned boundary.
use super::{
    direct,
    lab::{Network, WAIT},
};
use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{
    Request, Response, StatusCode, body::Incoming, service::service_fn,
};
use hyper_util::rt::TokioIo;
use iroh::endpoint::Connection;
use std::{
    convert::Infallible,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

type Body = Full<Bytes>;
struct Client {
    connection: Connection,
    cancel: CancellationToken,
    verified: bool,
}
impl Client {
    async fn request(
        &self,
        request: Request<Body>,
    ) -> Result<Response<Incoming>> {
        let io = direct::open(&self.connection, &self.cancel).await?;
        let (mut sender, connection) =
            hyper::client::conn::http1::handshake(TokioIo::new(io)).await?;
        tokio::spawn(async move {
            let _ = connection.with_upgrades().await;
        });
        Ok(sender.send_request(request).await?)
    }
    async fn verify(&mut self, key: iroh::EndpointId, id: Uuid) -> Result<()> {
        ensure!(self.connection.remote_id() == key, "endpoint pin mismatch");
        let response = self
            .request(
                Request::builder()
                    .uri("/.well-known/ferrex-connect")
                    .body(Full::default())?,
            )
            .await?;
        let body = response.into_body().collect().await?.to_bytes();
        let identity: serde_json::Value = serde_json::from_slice(&body)?;
        ensure!(
            identity["version"] == 1
                && identity["server_id"] == id.to_string()
                && identity["endpoint_key"] == key.to_string(),
            "server identity mismatch"
        );
        self.verified = true;
        Ok(())
    }
    async fn get(
        &self,
        path: &str,
        upgrade: bool,
    ) -> Result<Response<Incoming>> {
        ensure!(
            self.verified,
            "application request before identity verification"
        );
        let mut request = Request::builder()
            .uri(path)
            .header("authorization", "Bearer synthetic-fixture")
            .header("range", "bytes=4-7");
        if upgrade {
            request = request
                .header("connection", "upgrade")
                .header("upgrade", "fixture-echo");
        }
        self.request(request.body(Full::default())?).await
    }
}

pub async fn run(name: &str) -> Result<()> {
    let network = Network::new(name, false).await?;
    let mut pair = network.pair().await?;
    let cancel = CancellationToken::new();
    let tasks = TaskTracker::new();
    let requests = Arc::new(AtomicUsize::new(0));
    let id = Uuid::new_v4();
    let identity = serde_json::json!({"version":1,"server_id":id,"endpoint_key":pair.server.id().to_string()}).to_string();
    let server = pair.server_conn.clone();
    tasks.spawn({
        let stop = cancel.clone();
        let children = tasks.clone();
        let requests = requests.clone();
        async move {
            while let Ok(io) = direct::accept(&server, &stop).await {
                let identity = identity.clone();
                let requests = requests.clone();
                let upgrades = children.clone();
                children.spawn(async move {
                    let service =
                        service_fn(move |mut request: Request<Incoming>| {
                            let identity = identity.clone();
                            let requests = requests.clone();
                            let upgrades = upgrades.clone();
                            async move {
                                let response = if request.uri().path()
                                    == "/.well-known/ferrex-connect"
                                {
                                    assert!(
                                        !request
                                            .headers()
                                            .contains_key("authorization")
                                    );
                                    Response::new(Full::new(Bytes::from(
                                        identity,
                                    )))
                                } else {
                                    requests.fetch_add(1, Ordering::SeqCst);
                                    assert_eq!(
                                        request.headers()["authorization"],
                                        "Bearer synthetic-fixture"
                                    );
                                    if request.uri().path() == "/upgrade" {
                                        let upgrade =
                                            hyper::upgrade::on(&mut request);
                                        upgrades.spawn(async move {
                                            let mut io = TokioIo::new(
                                                upgrade.await.unwrap(),
                                            );
                                            let mut bytes = vec![0; 65536];
                                            io.read_exact(&mut bytes)
                                                .await
                                                .unwrap();
                                            io.write_all(&bytes).await.unwrap();
                                            // Wait for explicit peer cancellation before dropping IO.
                                            let _ = io.read_u8().await;
                                        });
                                        Response::builder()
                                            .status(
                                                StatusCode::SWITCHING_PROTOCOLS,
                                            )
                                            .header("connection", "upgrade")
                                            .header("upgrade", "fixture-echo")
                                            .body(Full::default())
                                            .unwrap()
                                    } else {
                                        assert_eq!(
                                            request.headers()["range"],
                                            "bytes=4-7"
                                        );
                                        Response::builder()
                                            .status(StatusCode::PARTIAL_CONTENT)
                                            .header(
                                                "content-range",
                                                "bytes 4-7/16",
                                            )
                                            .body(Full::new(
                                                Bytes::from_static(b"4567"),
                                            ))
                                            .unwrap()
                                    }
                                };
                                Ok::<_, Infallible>(response)
                            }
                        });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(io), service)
                        .with_upgrades()
                        .await;
                });
            }
        }
    });
    let mut client = Client {
        connection: pair.client_conn.clone(),
        cancel: cancel.clone(),
        verified: false,
    };
    match name {
        "wrong-key" => {
            let error = client
                .verify(iroh::SecretKey::generate().public(), id)
                .await
                .expect_err("wrong key accepted");
            ensure!(
                error.to_string() == "endpoint pin mismatch",
                "unexpected identity error: {error:#}"
            );
            ensure!(client.get("/file", false).await.is_err());
            ensure!(pair.client_conn.stats().frame_tx.stream == 0);
        }
        "wrong-uuid" => {
            let error = client
                .verify(pair.server.id(), Uuid::new_v4())
                .await
                .expect_err("wrong UUID accepted");
            ensure!(
                error.to_string() == "server identity mismatch",
                "unexpected identity error: {error:#}"
            );
            ensure!(client.get("/file", false).await.is_err());
        }
        _ => {
            client.verify(pair.server.id(), id).await?;
            // Concurrent ranges, followed by a fresh request (seek/restart).
            let requests = (0..4).map(|_| async {
                let response = client.get("/file", false).await?;
                ensure!(response.status() == 206);
                ensure!(response.headers()["content-range"] == "bytes 4-7/16");
                ensure!(
                    response.into_body().collect().await?.to_bytes() == "4567"
                );
                anyhow::Ok(())
            });
            futures_util::future::try_join_all(requests).await?;
            let restart = client.get("/file", false).await?;
            ensure!(restart.status() == 206);
            ensure!(restart.into_body().collect().await?.to_bytes() == "4567");
            let mut response = client.get("/upgrade", true).await?;
            ensure!(response.status() == 101);
            let mut upgraded =
                TokioIo::new(hyper::upgrade::on(&mut response).await?);
            let bytes = vec![0x61; 65536];
            upgraded.write_all(&bytes).await?;
            let mut actual = vec![0; bytes.len()];
            upgraded.read_exact(&mut actual).await?;
            ensure!(bytes == actual);
            network.cut_direct(true).await?;
            // An upgraded stream retains the same restriction after HTTP leaves.
            let result = async {
                upgraded.write_all(&bytes).await?;
                upgraded.read_exact(&mut actual).await?;
                anyhow::Ok(())
            };
            ensure!(tokio::time::timeout(WAIT, result).await?.is_err());
        }
    }
    if name != "http" {
        ensure!(
            requests.load(Ordering::SeqCst) == 0,
            "identity mismatch forwarded credentials"
        );
    }
    cancel.cancel();
    tasks.close();
    tokio::time::timeout(WAIT, tasks.wait())
        .await
        .context("cancelled HTTP work did not finish")?;
    drop(client);
    pair.assert_no_relay_data()?;
    pair.close().await?;
    super::qlog::check(&network.output, false, 2).await?;
    network.close().await
}
