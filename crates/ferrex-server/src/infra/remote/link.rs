use super::{RemoteHub, actor::Registration, party::No};
use crate::{
    handlers::users::auth::middleware::ValidatedAuthSessionContext,
    infra::{
        app_state::AppState, author::address_behind, direct_connect::DirectPeer,
    },
};
use axum::{
    Extension,
    extract::{
        ConnectInfo, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode},
    response::Response,
};
use ferrex_core::domain::users::user::User;
use ferrex_remote_core::{Event, wire::*};
use futures_util::{SinkExt, StreamExt};
use std::{net::SocketAddr, time::Duration};
use uuid::Uuid;

/// How long a look at the access of a screen can take.
const LOOK_LIMIT: Duration = Duration::from_secs(8);
/// A step to another programme is written down as well. If it is cut off,
/// nobody knows whether it was taken.
const STEP_LIMIT: Duration = Duration::from_secs(25);

fn device_key(
    account_id: Uuid,
    metadata: &serde_json::Value,
) -> Option<DeviceKey> {
    let client_device_id =
        Uuid::parse_str(metadata.get("device_id")?.as_str()?).ok()?;
    (!client_device_id.is_nil()).then_some(DeviceKey {
        account_id,
        client_device_id,
    })
}

struct LiveLogin {
    key: DeviceKey,
    device_session_id: Uuid,
    unexpired_device: bool,
    name: Option<Text>,
}

/// The final eligibility read is shared with websocket admission. Resolve
/// the natural client ID and the database device session in the same row.
async fn live_login(
    state: &AppState,
    account: Uuid,
    login: Uuid,
) -> Result<LiveLogin, StatusCode> {
    let row = sqlx::query_file!("src/infra/remote/login.sql", login, account)
        .fetch_optional(state.postgres().pool())
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::FORBIDDEN)?;
    let key = row
        .metadata
        .as_ref()
        .and_then(|m| device_key(account, m))
        .ok_or(StatusCode::FORBIDDEN)?;
    Ok(LiveLogin {
        key,
        device_session_id: row.device_session_id,
        unexpired_device: row.unexpired,
        name: row.device_name.and_then(|name| Text::new(name).ok()),
    })
}

/// Derive identity from the current device login. Also require unexpired
/// trust when the device has a deadline.
pub async fn story_device(
    state: &AppState,
    account: Uuid,
    login: Uuid,
) -> Option<(DeviceKey, Uuid)> {
    let live = live_login(state, account, login).await.ok()?;
    live.unexpired_device
        .then_some((live.key, live.device_session_id))
}

pub async fn upgrade(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(auth): Extension<ValidatedAuthSessionContext>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    direct: Option<Extension<DirectPeer>>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    // Identity and eligibility are checked once, against the validated device login.
    // No row lock and no store handle enter the actor or per-frame path.
    // Discover only the stable natural key first. Register its committed-revocation
    // observation before the final auth eligibility read so neither side of that
    // read, the HTTP upgrade, nor a delayed Hello can lose a revocation.
    // The macro reads metadata as nullable so a NULL keeps mapping to 500.
    let row=sqlx::query!(r#"SELECT d.metadata AS "metadata?" FROM auth_sessions s JOIN auth_device_sessions d ON d.id=s.device_session_id AND d.user_id=s.user_id WHERE s.id=$1 AND s.user_id=$2"#,
        auth.session_id, user.id).fetch_optional(state.postgres().pool()).await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?.ok_or(StatusCode::FORBIDDEN)?;
    let metadata: serde_json::Value =
        row.metadata.ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
    let key = device_key(user.id, &metadata).ok_or(StatusCode::FORBIDDEN)?;
    let hub = state.context().remote();
    let mut registration = hub.register(key, auth.session_id);
    registration.address = address_behind(
        peer.map(|Extension(ConnectInfo(peer))| peer.ip()),
        &headers,
        state.config().security.trust_proxy_headers && direct.is_none(),
    );
    let live = live_login(&state, user.id, auth.session_id).await?;
    if live.key != key {
        return Err(StatusCode::FORBIDDEN);
    }
    // Name decoding is best effort and cannot change link eligibility.
    if let Some(name) = live.name {
        registration
            .display_name
            .lock()
            .unwrap()
            .get_or_insert(name);
    }

    Ok(ws
        .max_message_size(ferrex_remote_core::wire::MAX_MESSAGE_BYTES)
        .max_frame_size(ferrex_remote_core::wire::MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| {
            serve_registered(socket, hub, registration, Some(state))
        }))
}
async fn serialize_off_thread(
    hub: &RemoteHub,
    work: impl FnOnce() -> Option<String> + Send + 'static,
) -> Option<String> {
    // Own the permit inside the blocking work. Dropping a socket's await does
    // not cancel spawn_blocking, so it must not release this capacity early.
    // Wait for bounded serialization work instead of rejecting another device.
    // The enclosing lifecycle select still cancels a waiting link promptly.
    let permit = hub.serialization.clone().acquire_owned().await.ok()?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .ok()?
}
/// Bound encoded bytes without introducing a collection-count quota. An
/// over-budget roster fails as a whole; supporting it requires protocol paging.
fn serialize_bounded(frame: &ServerFrame, limit: usize) -> Option<String> {
    struct Output {
        bytes: Vec<u8>,
        limit: usize,
    }
    impl std::io::Write for Output {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
                return Err(std::io::Error::other("remote frame byte budget"));
            }
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut output = Output {
        bytes: Vec::new(),
        limit,
    };
    if let Err(error) = serde_json::to_writer(&mut output, frame) {
        tracing::error!(limit, %error,
            "Remote frame exceeds transport byte budget; large rosters require protocol paging");
        return None;
    }
    String::from_utf8(output.bytes).ok()
}
async fn serialize(hub: &RemoteHub, frame: &ServerFrame) -> Option<String> {
    if matches!(frame, ServerFrame::Pong { .. }) {
        // Keep the inline timestamp exchange independent of serialization work.
        return serde_json::to_string(frame).ok();
    }
    let frame = frame.clone();
    serialize_off_thread(hub, move || {
        serialize_bounded(&frame, MAX_MESSAGE_BYTES)
    })
    .await
}
async fn send(
    hub: &RemoteHub,
    socket: &mut WebSocket,
    frame: &ServerFrame,
) -> bool {
    let Some(text) = serialize(hub, frame).await else {
        return false;
    };
    if text.len() > MAX_MESSAGE_BYTES {
        tracing::error!(
            bytes = text.len(),
            limit = MAX_MESSAGE_BYTES,
            "Remote frame exceeds transport byte budget; large rosters require protocol paging"
        );
        return false;
    }
    tokio::time::timeout(
        Duration::from_millis(350),
        socket.send(Message::Text(text.into())),
    )
    .await
    .is_ok_and(|r| r.is_ok())
}
async fn finish(socket: &mut WebSocket, code: ErrorCode) {
    // One absolute lifecycle budget, including Error and close. Any prior blocked
    // write/enqueue was cancelled by the outer lifecycle select before entering.
    let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
    let frame = serde_json::to_string(&ServerFrame::Error { code }).unwrap();
    let _ = tokio::time::timeout_at(deadline, async {
        let _ = socket.send(Message::Text(frame.into())).await;
        let _ = socket.close().await;
    })
    .await;
}
#[cfg(test)]
async fn serve(socket: WebSocket, hub: RemoteHub, key: DeviceKey) {
    let registration = hub.register(key, Uuid::new_v4());
    serve_registered(socket, hub, registration, None).await
}
fn renderer_sample(frame: &ClientFrame, version: u16) -> Option<(Uuid, Uuid)> {
    use ferrex_remote_core::party::{
        CHANNEL_VERSION, PRESENCE_VERSION, PartyRequest,
    };
    let ClientFrame::Intent {
        intent: Intent::Party { request },
        ..
    } = frame
    else {
        return None;
    };
    let (channel, launch) = match request {
        PartyRequest::ChannelPulse { channel, launch }
            if version >= PRESENCE_VERSION =>
        {
            (*channel, *launch)
        }
        PartyRequest::ChannelPlayback {
            output: Some(output),
        }
        | PartyRequest::ResumeChannel { output }
            if version >= CHANNEL_VERSION =>
        {
            (output.channel, output.launch)
        }
        _ => return None,
    };
    (!channel.is_nil() && !launch.is_nil()).then_some((channel, launch))
}

// Keep at most the newest sample and one write in flight. A slow database
// must not delay the socket, room admissions, or the shared playback clock.
async fn record_renderers(
    state: Option<&AppState>,
    key: DeviceKey,
    mut samples: tokio::sync::watch::Receiver<Option<(Uuid, Uuid)>>,
) -> ErrorCode {
    use ferrex_core::database::repositories::channels::PostgresChannelRepository;
    let repository = state
        .map(|s| PostgresChannelRepository::new(s.postgres().pool().clone()));
    let mut unavailable = false;
    while samples.changed().await.is_ok() {
        let latest = *samples.borrow_and_update();
        if let (Some(repo), Some((channel, launch))) = (&repository, latest) {
            let saved = tokio::time::timeout(
                Duration::from_secs(2),
                repo.channel_rendering(
                    key.account_id,
                    key.client_device_id,
                    channel,
                    launch,
                ),
            )
            .await;
            // An obsolete ticket is a normal race. Report a storage failure
            // once per outage without including any playback identities.
            let failed = !matches!(saved, Ok(Ok(_)));
            if failed && !unavailable {
                tracing::warn!(
                    "Channel player presence could not be refreshed"
                );
            }
            unavailable = failed;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    ErrorCode::ServerRestarting
}

async fn serve_registered(
    mut socket: WebSocket,
    hub: RemoteHub,
    registration: Registration,
    access: Option<AppState>,
) {
    let mut attached = None;
    let mut terminal = registration.observed.clone();
    let early_terminal = *terminal.borrow();
    if let Some(code) = early_terminal {
        finish(&mut socket, code).await;
        return;
    }
    let code = tokio::select! {
        biased;
        _ = hub.cancelled() => ErrorCode::ServerRestarting,
        _ = terminal.changed() => (*terminal.borrow()).unwrap_or(ErrorCode::ServerRestarting),
        code = async {
            // A newly upgraded foreground link has the existing 15s presence
            // budget to deliver its first application frame, including Hello.
            let first = tokio::time::timeout(Duration::from_secs(15), socket.next()).await;
            let hello = match first {
                Ok(Some(Ok(Message::Text(text)))) => match serde_json::from_str::<ClientFrame>(&text) {
                    Ok(ClientFrame::Hello(hello)) => hello,
                    _ => return ErrorCode::InvalidData,
                },
                Err(_) => return ErrorCode::PingTimeout,
                _ => return ErrorCode::InvalidData,
            };
            let link = registration.link;
            attached = Some(link);
            let version = hello.party_version.unwrap_or(1);
            let (renderer, samples) = tokio::sync::watch::channel(None);
            let Some(mut incoming) = hub.attach(&registration, hello).await else { return ErrorCode::ServerRestarting; };
            let mut terminal = incoming.terminal.clone();
            if let Some(code) = *terminal.borrow() { return code; }
            tokio::select! {
                biased;
                _ = terminal.changed() => (*terminal.borrow()).unwrap_or(ErrorCode::ServerRestarting),
                code = record_renderers(access.as_ref(), registration.key, samples) => code,
                // Content reads are bounded to one in flight per requesting
                // link. Neither a slow catalog nor cancellation blocks the
                // account hub, clock exchange or other players.
                code = async {
                    let mut told = false;
                    while let Some(check) = incoming.checks.recv().await {
                        let decision = if let Some(state) = &access {
                            let limit = if check.lookup.takes_step() { STEP_LIMIT } else { LOOK_LIMIT };
                            tokio::time::timeout(limit,
                                super::party::authorize(state, registration.key, registration.login(), &check))
                                .await.unwrap_or(Err(No::Failed))
                        } else { Err(No::Refused) };
                        let failed = matches!(decision, Err(No::Failed));
                        // Once per outage. A screen keeps its seat meanwhile.
                        if failed && !told {
                            tracing::warn!("Access to a watch party could not be checked");
                        }
                        told = failed;
                        if !hub.party_access(link, check, decision).await {
                            break;
                        }
                    }
                    ErrorCode::ServerRestarting
                } => code,
                code = async {
                    let mut welcomed = false;
                    loop {
                        tokio::select! {
                            biased;
                            frame = incoming.commands.recv() => {
                                let Some(frame) = frame else { return ErrorCode::ServerRestarting; };
                                welcomed |= matches!(frame, ServerFrame::Welcome { .. });
                                if !send(&hub, &mut socket, &frame).await { return ErrorCode::Overflow; }
                            }
                            changed = incoming.roster.changed(), if welcomed => {
                                if changed.is_err() { return ErrorCode::ServerRestarting; }
                                let roster = incoming.roster.borrow_and_update().clone();
                                if let Some(roster) = roster { if !send(&hub, &mut socket, &ServerFrame::Roster(roster)).await { return ErrorCode::Overflow; } }
                            }
                            message = socket.next() => match message {
                                Some(Ok(Message::Text(text))) => {
                                    let s1 = hub.now_us();
                                    match serde_json::from_str::<ClientFrame>(&text) {
                                        Ok(frame) => {
                                            if welcomed && let Some(sample) = renderer_sample(&frame, version) {
                                                renderer.send_replace(Some(sample));
                                            }
                                            if let ClientFrame::Ping { c0, .. } = frame {
                                                if !send(&hub, &mut socket, &ServerFrame::Pong { c0, s1, s2: hub.now_us() }).await { return ErrorCode::Overflow; }
                                            }
                                            if !hub.event(Event::Frame { link, frame }).await { return ErrorCode::ServerRestarting; }
                                        }
                                        Err(_) => return ErrorCode::InvalidData,
                                    }
                                }
                                Some(Ok(Message::Ping(bytes))) => { if socket.send(Message::Pong(bytes)).await.is_err() { return ErrorCode::Overflow; } }
                                Some(Ok(Message::Pong(_))) => {},
                                _ => return ErrorCode::InvalidData,
                            }
                        }
                    }
                } => code,
            }
        } => code,
    };
    finish(&mut socket, code).await;
    if let Some(link) = attached {
        tokio::select! { _ = hub.cancelled() => {}, _ = hub.event(Event::Lost { link }) => {} }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn story_device_uses_the_authenticated_account_and_real_client_id() {
        let account = Uuid::new_v4();
        let client = Uuid::new_v4();
        let metadata = serde_json::json!({
            "device_id": client,
            "account_id": Uuid::new_v4(),
            "device_session_id": Uuid::new_v4(),
        });
        assert_eq!(
            device_key(account, &metadata),
            Some(DeviceKey {
                account_id: account,
                client_device_id: client,
            })
        );
        for missing in [
            serde_json::json!({"client_device_id": client}),
            serde_json::json!({"device_id": Uuid::nil()}),
            serde_json::json!({"device_id": "invalid"}),
            serde_json::json!({"device_id": 10}),
        ] {
            assert_eq!(device_key(account, &missing), None);
        }
    }
    use axum::{Router, routing::get};
    use tokio_tungstenite::{
        connect_async, tungstenite::Message as WireMessage,
    };
    type Client = tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >;
    #[test]
    fn roster_byte_budget_refuses_the_whole_frame_instead_of_truncating_devices()
     {
        let fixtures: Vec<ServerFrame> = serde_json::from_str(include_str!(
            "../../../../../fixtures/remote/server-v1.json"
        ))
        .unwrap();
        let mut roster = fixtures
            .into_iter()
            .find_map(|f| match f {
                ServerFrame::Roster(r) => Some(r),
                _ => None,
            })
            .unwrap();
        roster.devices = vec![roster.devices[0].clone(); 80];
        let frame = ServerFrame::Roster(roster);
        let expected = serde_json::to_string(&frame).unwrap();
        assert!(serialize_bounded(&frame, expected.len() - 1).is_none());
        let encoded = serialize_bounded(&frame, expected.len()).unwrap();
        assert_eq!(encoded, expected);
        assert_eq!(
            serde_json::from_str::<ServerFrame>(&encoded).unwrap(),
            frame
        );
    }
    #[tokio::test]
    async fn cancelled_serialization_keeps_its_capacity_until_work_finishes() {
        let hub = RemoteHub::spawn();
        let reserved = hub
            .serialization
            .clone()
            .acquire_many_owned(63)
            .await
            .unwrap();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let worker_hub = hub.clone();
        let waiting = tokio::spawn(async move {
            serialize_off_thread(&worker_hub, move || {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Some("finished".into())
            })
            .await
        });
        started_rx.await.unwrap();
        waiting.abort();
        let _ = waiting.await;
        assert_eq!(hub.serialization.available_permits(), 0);
        assert!(
            tokio::time::timeout(
                Duration::from_millis(20),
                serialize_off_thread(&hub, || Some(
                    "waits for capacity".into()
                ))
            )
            .await
            .is_err()
        );
        // Pool pressure cannot delay the inline clock exchange or shut down hub.
        let pong = ServerFrame::Pong {
            c0: 1,
            s1: 2,
            s2: 3,
        };
        assert_eq!(
            serialize(&hub, &pong).await.unwrap(),
            serde_json::to_string(&pong).unwrap()
        );
        release_tx.send(()).unwrap();
        let recovered = tokio::time::timeout(
            Duration::from_millis(500),
            hub.serialization.clone().acquire_owned(),
        )
        .await
        .unwrap()
        .unwrap();
        drop((reserved, recovered));
        assert_eq!(hub.serialization.available_permits(), 64);
        assert!(
            serialize_off_thread(&hub, || Some("replacement".into()))
                .await
                .is_some()
        );
        hub.shutdown();
    }
    fn hello(name: &str) -> ClientFrame {
        ClientFrame::Hello(Hello {
            protocol: PROTOCOL,
            party_version: None,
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
    async fn legal_maximal_roster_crosses_socket_without_frame_limit_disconnect()
     {
        let fixtures: Vec<ServerFrame> = serde_json::from_str(include_str!(
            "../../../../../fixtures/remote/server-v1.json"
        ))
        .unwrap();
        let mut roster = fixtures
            .into_iter()
            .find_map(|frame| {
                if let ServerFrame::Roster(r) = frame {
                    Some(r)
                } else {
                    None
                }
            })
            .unwrap();
        let mut device = roster.devices[0].clone();
        device.state.name = Text::new("\u{0001}".repeat(1024)).unwrap();
        device.state.last_intents = Limited::new(
            (0..64)
                .map(|_| Remembered {
                    intent: IntentKey {
                        controller: device.key,
                        id: Uuid::new_v4(),
                    },
                    outcome: IntentOutcome::Failed {
                        reason: FailedReason::LoadFailed {
                            detail: Text::new("\u{0001}".repeat(1024)).unwrap(),
                        },
                    },
                })
                .collect(),
        )
        .unwrap();
        let session = device.state.session.as_mut().unwrap();
        session.queue = Limited::new(vec![session.item.clone(); 64]).unwrap();
        roster.devices = vec![device; 80];
        let frame = ServerFrame::Roster(roster);
        let length = serde_json::to_vec(&frame).unwrap().len();
        assert!(length > 64 * 1024);
        assert!(length < MAX_MESSAGE_BYTES);
        let expected = frame.clone();
        let app = Router::new().route(
            "/",
            get(move |ws: WebSocketUpgrade| {
                let frame = frame.clone();
                async move {
                    ws.max_message_size(MAX_MESSAGE_BYTES)
                        .max_frame_size(MAX_MESSAGE_BYTES)
                        .on_upgrade(move |mut socket| async move {
                            let hub = RemoteHub::spawn();
                            assert!(send(&hub, &mut socket, &frame).await);
                            assert!(
                                send(
                                    &hub,
                                    &mut socket,
                                    &ServerFrame::Pong {
                                        c0: 1,
                                        s1: 2,
                                        s2: 3
                                    }
                                )
                                .await
                            );
                        })
                }
            }),
        );
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        let server =
            tokio::spawn(
                async move { axum::serve(listener, app).await.unwrap() },
            );
        let mut config =
            tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default(
            );
        config.max_message_size = Some(MAX_MESSAGE_BYTES);
        config.max_frame_size = Some(MAX_MESSAGE_BYTES);
        let (mut client, _) = tokio_tungstenite::connect_async_with_config(
            url,
            Some(config),
            false,
        )
        .await
        .unwrap();
        assert_eq!(read(&mut client).await, expected);
        assert_eq!(
            read(&mut client).await,
            ServerFrame::Pong {
                c0: 1,
                s1: 2,
                s2: 3
            }
        );
        server.abort();
    }
    #[tokio::test]
    async fn shutdown_cancels_an_already_blocked_actor_enqueue() {
        let (hub, _congested, entered) = RemoteHub::congested_for_test();
        let key = key();
        let served = hub.clone();
        let app =
            Router::new().route(
                "/",
                get(move |ws: WebSocketUpgrade| {
                    let hub = served.clone();
                    async move {
                        ws.on_upgrade(move |socket| serve(socket, hub, key))
                    }
                }),
            );
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        let server =
            tokio::spawn(
                async move { axum::serve(listener, app).await.unwrap() },
            );
        let (mut client, _) = connect_async(url).await.unwrap();
        write(&mut client, hello("blocked-attach")).await;
        // The actual connected task reached the full queue and suspended its enqueue.
        entered.notified().await;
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
    #[tokio::test]
    async fn committed_account_revocation_cancels_a_queued_attach() {
        let (hub, _congested, entered) = RemoteHub::congested_for_test();
        let key = key();
        let served = hub.clone();
        let app =
            Router::new().route(
                "/",
                get(move |ws: WebSocketUpgrade| {
                    let hub = served.clone();
                    async move {
                        ws.on_upgrade(move |socket| serve(socket, hub, key))
                    }
                }),
            );
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        let server =
            tokio::spawn(
                async move { axum::serve(listener, app).await.unwrap() },
            );
        let (mut client, _) = connect_async(url).await.unwrap();
        write(&mut client, hello("queued-revocation")).await;
        entered.notified().await;
        hub.revoke_account(key.account_id).await;
        assert_eq!(
            read(&mut client).await,
            ServerFrame::Error {
                code: ErrorCode::Revoked
            }
        );
        server.abort();
    }
    #[tokio::test]
    async fn pre_hello_socket_observes_shutdown_inside_existing_lifecycle_budget()
     {
        let (hub, url, server) = start(key()).await;
        let (mut client, _) = connect_async(&url).await.unwrap();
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
        write(
            &mut first,
            ClientFrame::Ping {
                c0: 123,
                rtt_us: None,
            },
        )
        .await;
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
        write(
            &mut second,
            ClientFrame::Ping {
                c0: 456,
                rtt_us: None,
            },
        )
        .await;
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
            party_version: None,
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
