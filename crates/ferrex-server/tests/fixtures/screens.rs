//! Authenticated player sockets shared by the channel and Story scenarios.
use super::console::Console;
use anyhow::{Context, Result};
use ferrex_core::{api::routes::v1, domain::users::auth::device::Platform};
use ferrex_remote_core::{party::*, wire::*};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::time::Duration;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};
use uuid::Uuid;

/// The HTTP fixture runs the scanner mailbox even with no scan workers.
/// A websocket can also be completing its disconnect when the last
/// response arrives. Keep one independent connection to this isolated
/// test database until PostgreSQL has observed the other clients leave.
pub async fn finish_server(c: Console, pool: PgPool) -> Result<()> {
    use sqlx::Connection;
    c.state
        .scan_control()
        .orchestrator()
        .runtime()
        .shutdown()
        .await?;
    drop(c);
    let mut observer = pool.acquire().await?.detach();
    let deadline =
        tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    // A dropped SQLx connection pings asynchronously before returning
    // to the idle queue. Let those returns complete before closing the
    // pool, including the last request from a disconnecting screen.
    while pool.num_idle() < pool.size() as usize {
        if tokio::time::Instant::now() >= deadline {
            anyhow::bail!("test pool still has checked-out connections");
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    loop {
        tokio::time::timeout_at(deadline, pool.close()).await?;
        let clients = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM pg_stat_activity WHERE datname=current_database()
               AND pid <> pg_backend_pid() AND backend_type='client backend'",
        ).fetch_one(&mut observer).await?;
        if clients == 0 {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            // Exclude statement text and parameters from diagnostics.
            let remaining = sqlx::query_as::<_, (String, String, i64, i64)>(
                "SELECT coalesce(state,'unknown'), coalesce(wait_event,'-'),
                    (1000 * extract(epoch FROM now() - backend_start))::bigint,
                    coalesce((1000 * extract(epoch FROM now() - state_change))::bigint,-1)
                 FROM pg_stat_activity WHERE datname=current_database()
                   AND pid <> pg_backend_pid() AND backend_type='client backend'",
            ).fetch_all(&mut observer).await?;
            let size = pool.size();
            anyhow::bail!("test pool size {size}, remaining: {remaining:?}");
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    observer.close().await?;
    Ok(())
}

pub struct Screen {
    pub auth: String,
    socket: WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>,
}

// WebSocket tasks can outlive the HTTP server. Disconnect all screens
// and close the pool before SQLx removes this test's database.
pub async fn disconnect<const N: usize>(
    mut screens: [Screen; N],
    console: Console,
    pool: PgPool,
) -> Result<()> {
    console.state.context().remote().shutdown();
    for screen in &mut screens {
        // Let the upgrade tasks finish. A permission change can have
        // closed a link before the server's shutdown signal arrives.
        tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(Ok(frame)) = screen.socket.next().await {
                if frame.is_close() {
                    break;
                }
            }
        })
        .await
        .context("test server did not close a party socket")?;
        let _ = screen.socket.close(None).await;
    }
    drop(screens);
    finish_server(console, pool).await
}

pub async fn device_login(c: &Console, user: &str) -> Result<String> {
    let id = Uuid::new_v4();
    let answer = c.server.post(v1::auth::device::LOGIN)
            .add_header("user-agent","FerrexAndroid/1.0 (Android TV)")
            .json(&json!({"username":user,"password":"Password#123","remember_device":false,
                "device_info":{
                    "device_id":id,"device_name":"Story screen","platform":Platform::Android,
                    "app_version":"2.3.4","hardware_id":format!("screen-{id}")
                }})).await;
    answer.assert_status_ok();
    let body: Value = answer.json();
    Ok(format!(
        "Bearer {}",
        body["data"]["access_token"].as_str().context("login")?
    ))
}

impl Screen {
    pub async fn connect(
        c: &Console,
        user: &str,
        version: u16,
    ) -> Result<Self> {
        let auth = device_login(c, user).await?;
        let mut url = c.server.server_address().unwrap();
        url.set_scheme("ws").unwrap();
        url.set_path("/api/v1/remote");
        let mut request = url.as_str().into_client_request()?;
        request.headers_mut().insert("Authorization", auth.parse()?);
        let (socket, _) = connect_async(request).await?;
        let mut screen = Self { auth, socket };
        screen
            .send(ClientFrame::Hello(Hello {
                protocol: PROTOCOL,
                party_version: Some(version),
                run: Uuid::new_v4(),
                roles: Limited::new(vec![
                    LinkRole::Controller,
                    LinkRole::Output,
                ])
                .unwrap(),
                platform: Text::new("desktop").unwrap(),
                caps: Caps {
                    video: true,
                    audio: true,
                },
                state: DeviceState {
                    name: Text::new("Screen").unwrap(),
                    accepts_remote_start: true,
                    background: false,
                    volume_ppm: 1_000_000,
                    session: None,
                    last_intents: Limited::default(),
                },
            }))
            .await?;
        Ok(screen)
    }

    pub async fn send(&mut self, frame: ClientFrame) -> Result<()> {
        self.socket
            .send(Message::Text(serde_json::to_string(&frame)?.into()))
            .await?;
        Ok(())
    }

    pub async fn request(&mut self, request: PartyRequest) -> Result<()> {
        self.send(ClientFrame::Intent {
            id: Uuid::new_v4(),
            intent: Intent::Party { request },
        })
        .await
    }

    pub async fn frame(&mut self) -> Result<ServerFrame> {
        let frame = self.socket.next().await.context("room closed")??;
        Ok(serde_json::from_str(frame.to_text()?)?)
    }

    pub async fn snapshot(
        &mut self,
        accept: impl Fn(&PartySnapshot) -> bool,
    ) -> Result<PartySnapshot> {
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                match self.frame().await? {
                    ServerFrame::Party(
                        PartyEvent::Changed { snapshot }
                        | PartyEvent::Joined { snapshot, .. },
                    ) if accept(&snapshot) => return Ok(snapshot),
                    ServerFrame::Party(PartyEvent::Refused {
                        problem, ..
                    }) => anyhow::bail!("room admission failed {problem:?}"),
                    _ => {}
                }
            }
        })
        .await?
    }
}
