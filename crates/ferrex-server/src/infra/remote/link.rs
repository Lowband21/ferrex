use super::RemoteHub;
use crate::{
    handlers::users::auth::middleware::ValidatedAuthSessionContext,
    infra::app_state::AppState,
};
use axum::{
    Extension,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::StatusCode,
    response::Response,
};
use ferrex_core::domain::users::user::User;
use ferrex_remote_core::{Event, LinkId, wire::*};
use futures_util::{SinkExt, StreamExt};
use sqlx::Row;
use std::time::Duration;
use uuid::Uuid;

pub async fn upgrade(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(auth): Extension<ValidatedAuthSessionContext>,
) -> Result<Response, StatusCode> {
    // Identity and eligibility are checked once, against the validated device login.
    // No row lock and no store handle enter the actor or per-frame path.
    let row = sqlx::query("SELECT d.metadata FROM auth_sessions s JOIN auth_device_sessions d ON d.id=s.device_session_id AND d.user_id=s.user_id WHERE s.id=$1 AND s.user_id=$2 AND NOT s.revoked AND s.revoked_at IS NULL AND s.expires_at>NOW() AND (s.scope='full' OR (s.scope='playback' AND s.metadata->>'ferrex_pin_login_v1'='true')) AND d.status::text IN ('pending','trusted') AND d.revoked_at IS NULL AND (d.locked_until IS NULL OR d.locked_until<=NOW())")
        .bind(auth.session_id).bind(user.id).fetch_optional(state.postgres().pool()).await.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?.ok_or(StatusCode::FORBIDDEN)?;
    let metadata: serde_json::Value = row
        .try_get("metadata")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let client_device_id = metadata
        .get("device_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .filter(|id| !id.is_nil())
        .ok_or(StatusCode::FORBIDDEN)?;
    let key = DeviceKey {
        account_id: user.id,
        client_device_id,
    };
    let hub = state.context().remote();
    Ok(ws
        .max_message_size(64 * 1024)
        .max_frame_size(64 * 1024)
        .on_upgrade(move |socket| serve(socket, hub, key)))
}
async fn send(socket: &mut WebSocket, frame: &ServerFrame) -> bool {
    let Ok(text) = serde_json::to_string(frame) else {
        return false;
    };
    tokio::time::timeout(
        Duration::from_millis(350),
        socket.send(Message::Text(text.into())),
    )
    .await
    .is_ok_and(|r| r.is_ok())
}
async fn finish(socket: &mut WebSocket, code: ErrorCode) {
    send(socket, &ServerFrame::Error { code }).await;
    let _ =
        tokio::time::timeout(Duration::from_millis(100), socket.close()).await;
}
async fn serve(mut socket: WebSocket, hub: RemoteHub, key: DeviceKey) {
    let first =
        tokio::time::timeout(Duration::from_secs(10), socket.next()).await;
    let hello = match first {
        Ok(Some(Ok(Message::Text(text)))) => {
            match serde_json::from_str::<ClientFrame>(&text) {
                Ok(ClientFrame::Hello(hello)) => hello,
                _ => {
                    finish(&mut socket, ErrorCode::InvalidData).await;
                    return;
                }
            }
        }
        _ => {
            finish(&mut socket, ErrorCode::InvalidData).await;
            return;
        }
    };
    let link = LinkId(Uuid::new_v4());
    let Some(mut incoming) = hub.attach(link, key, hello).await else {
        finish(&mut socket, ErrorCode::ServerRestarting).await;
        return;
    };
    let mut welcomed = false;
    loop {
        tokio::select! {
            biased;
            _ = incoming.terminal.changed() => {
                let code = (*incoming.terminal.borrow()).unwrap_or(ErrorCode::ServerRestarting);
                finish(&mut socket, code).await;
                break;
            }
            frame = incoming.commands.recv() => {
                let Some(frame) = frame else { finish(&mut socket, ErrorCode::ServerRestarting).await; break; };
                welcomed |= matches!(frame, ServerFrame::Welcome { .. });
                if !send(&mut socket, &frame).await { break; }
            }
            changed = incoming.roster.changed(), if welcomed => {
                if changed.is_err() { break; }
                let roster = incoming.roster.borrow_and_update().clone();
                if let Some(roster) = roster { if !send(&mut socket, &ServerFrame::Roster(roster)).await { break; } }
            }
            message = socket.next() => {
                match message {
                    Some(Ok(Message::Text(text))) => {
                        let s1 = hub.now_us();
                        match serde_json::from_str::<ClientFrame>(&text) {
                            Ok(frame) => {
                                if let ClientFrame::Ping { c0 } = frame {
                                    if !send(&mut socket, &ServerFrame::Pong { c0, s1, s2: hub.now_us() }).await { break; }
                                }
                                if !hub.event(Event::Frame { link, frame }).await { break; }
                            }
                            Err(_) => { hub.event(Event::Invalid { link }).await; }
                        }
                    }
                    Some(Ok(Message::Ping(bytes))) => { if !tokio::time::timeout(Duration::from_millis(350), socket.send(Message::Pong(bytes))).await.is_ok_and(|r| r.is_ok()) { break; } }
                    Some(Ok(Message::Pong(_))) => {},
                    _ => break,
                }
            }
        }
    }
    hub.event(Event::Lost { link }).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::get};
    use tokio_tungstenite::{
        connect_async, tungstenite::Message as WireMessage,
    };
    type Client = tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >;
    fn hello(name: &str) -> ClientFrame {
        ClientFrame::Hello(Hello {
            protocol: PROTOCOL,
            run: Uuid::new_v4(),
            roles: Limited::new(vec![LinkRole::Output, LinkRole::Controller])
                .unwrap(),
            platform: Text::new("socket-test").unwrap(),
            caps: Caps {
                video: true,
                audio: false,
            },
            state: DeviceState {
                name: Text::new(name).unwrap(),
                accepts_remote_start: true,
                background: false,
                volume_ppm: 1_000_000,
                session: None,
                last_intents: Limited::default(),
            },
        })
    }
    async fn read(client: &mut Client) -> ServerFrame {
        let message =
            tokio::time::timeout(Duration::from_secs(2), client.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
        let WireMessage::Text(text) = message else {
            panic!("expected remote JSON")
        };
        serde_json::from_str(&text).unwrap()
    }
    async fn write(client: &mut Client, frame: ClientFrame) {
        client
            .send(WireMessage::Text(
                serde_json::to_string(&frame).unwrap().into(),
            ))
            .await
            .unwrap();
    }
    async fn start(
        key: DeviceKey,
    ) -> (RemoteHub, String, tokio::task::JoinHandle<()>) {
        let hub = RemoteHub::spawn();
        let app = Router::new().route(
            "/",
            get({
                let hub = hub.clone();
                move |ws: WebSocketUpgrade| {
                    let hub = hub.clone();
                    async move {
                        ws.on_upgrade(move |socket| serve(socket, hub, key))
                    }
                }
            }),
        );
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (hub, format!("ws://{address}/"), task)
    }
    fn key() -> DeviceKey {
        DeviceKey {
            account_id: Uuid::new_v4(),
            client_device_id: Uuid::new_v4(),
        }
    }
    #[tokio::test]
    async fn socket_welcome_roster_ping_replacement_and_revocation_are_ordered()
    {
        let key = key();
        let (hub, url, server) = start(key).await;
        let (mut first, _) = connect_async(&url).await.unwrap();
        write(&mut first, hello("one")).await;
        assert!(
            matches!(read(&mut first).await,ServerFrame::Welcome { you,.. } if you==key)
        );
        assert!(
            matches!(read(&mut first).await,ServerFrame::Roster(r) if r.devices.len()==1)
        );
        write(&mut first, ClientFrame::Ping { c0: 123 }).await;
        assert!(
            matches!(read(&mut first).await,ServerFrame::Pong { c0:123,s1,s2 } if s2>=s1)
        );
        let (mut second, _) = connect_async(&url).await.unwrap();
        write(&mut second, hello("two")).await;
        assert!(matches!(
            read(&mut second).await,
            ServerFrame::Welcome { .. }
        ));
        assert!(matches!(read(&mut second).await, ServerFrame::Roster(_)));
        assert_eq!(
            read(&mut first).await,
            ServerFrame::Error {
                code: ErrorCode::Replaced
            }
        );
        // Closing the old socket cannot disconnect the replacement.
        drop(first);
        write(&mut second, ClientFrame::Ping { c0: 456 }).await;
        assert!(matches!(
            read(&mut second).await,
            ServerFrame::Pong { c0: 456, .. }
        ));
        hub.event(Event::Revoke { key }).await;
        assert_eq!(
            read(&mut second).await,
            ServerFrame::Error {
                code: ErrorCode::Revoked
            }
        );
        server.abort();
        hub.shutdown();
    }
    #[tokio::test]
    async fn malformed_and_shutdown_sockets_receive_error_before_close() {
        let (hub, url, server) = start(key()).await;
        let (mut invalid, _) = connect_async(&url).await.unwrap();
        invalid.send(WireMessage::Text("{}".into())).await.unwrap();
        assert_eq!(
            read(&mut invalid).await,
            ServerFrame::Error {
                code: ErrorCode::InvalidData
            }
        );
        let (mut client, _) = connect_async(&url).await.unwrap();
        write(&mut client, hello("shutdown")).await;
        assert!(matches!(
            read(&mut client).await,
            ServerFrame::Welcome { .. }
        ));
        read(&mut client).await;
        let start = std::time::Instant::now();
        hub.shutdown();
        assert_eq!(
            read(&mut client).await,
            ServerFrame::Error {
                code: ErrorCode::ServerRestarting
            }
        );
        assert!(start.elapsed() < Duration::from_millis(500));
        server.abort();
    }
}

#[cfg(test)]
mod presence_tests {
    use super::*;
    use axum::{Router, routing::get};
    use tokio_tungstenite::{
        connect_async, tungstenite::Message as WireMessage,
    };
    #[tokio::test]
    async fn transport_ping_does_not_keep_a_frozen_application_present() {
        let hub = RemoteHub::spawn();
        let key = DeviceKey {
            account_id: Uuid::new_v4(),
            client_device_id: Uuid::new_v4(),
        };
        let app = Router::new().route(
            "/",
            get({
                let hub = hub.clone();
                move |ws: WebSocketUpgrade| {
                    let hub = hub.clone();
                    async move {
                        ws.on_upgrade(move |socket| serve(socket, hub, key))
                    }
                }
            }),
        );
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let (mut client, _) = connect_async(url).await.unwrap();
        let hello = ClientFrame::Hello(Hello {
            protocol: PROTOCOL,
            run: Uuid::new_v4(),
            roles: Limited::new(vec![LinkRole::Output]).unwrap(),
            platform: Text::new("frozen-main-loop").unwrap(),
            caps: Caps {
                video: true,
                audio: false,
            },
            state: DeviceState {
                name: Text::new("fixture").unwrap(),
                accepts_remote_start: true,
                background: false,
                volume_ppm: 1_000_000,
                session: None,
                last_intents: Limited::default(),
            },
        });
        client
            .send(WireMessage::Text(
                serde_json::to_string(&hello).unwrap().into(),
            ))
            .await
            .unwrap();
        let start = std::time::Instant::now();
        let mut timer = tokio::time::interval(Duration::from_secs(1));
        let deadline = tokio::time::sleep(Duration::from_secs(18));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                _=timer.tick() => { client.send(WireMessage::Ping(vec![1].into())).await.unwrap(); }
                message=client.next() => {
                    if let Some(Ok(WireMessage::Text(text)))=message {
                        if let Ok(ServerFrame::Error { code })=serde_json::from_str(&text) {
                            assert_eq!(code,ErrorCode::PingTimeout);
                            assert!(start.elapsed()>=Duration::from_secs(14));
                            assert!(start.elapsed()<Duration::from_secs(17));
                            break;
                        }
                    }
                }
                _=&mut deadline => panic!("application presence did not expire"),
            }
        }
        hub.shutdown();
        server.abort();
    }
}
