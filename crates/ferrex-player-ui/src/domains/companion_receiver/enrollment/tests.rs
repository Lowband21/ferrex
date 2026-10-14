use super::*;
use ferrex_core::player_prelude::AuthToken;
use ferrex_player_api::ApiClient;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

pub(crate) struct Request {
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) body: Vec<u8>,
}
pub(crate) struct Reply {
    pub(crate) data: Value,
    pub(crate) truncate: bool,
    pub(crate) status: u16,
}
pub(crate) fn serve(
    count: usize,
    mut handler: impl FnMut(Request) -> Reply + Send + 'static,
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let thread = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(20);
        for _ in 0..count {
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock =>
                    {
                        assert!(
                            Instant::now() < deadline,
                            "enrollment HTTP did not finish"
                        );
                        thread::sleep(Duration::from_millis(1));
                    }
                    Err(error) => panic!("{error}"),
                }
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let (end, len) = loop {
                let mut buffer = [0; 4096];
                let n = socket.read(&mut buffer).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buffer[..n]);
                if let Some(end) =
                    bytes.windows(4).position(|b| b == b"\r\n\r\n")
                {
                    let head = String::from_utf8_lossy(&bytes[..end]);
                    let len = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length: ")
                                .and_then(|v| v.parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if bytes.len() >= end + 4 + len {
                        break (end, len);
                    }
                }
            };
            let head = String::from_utf8_lossy(&bytes[..end]);
            let mut first = head.lines().next().unwrap().split_whitespace();
            let request = Request {
                method: first.next().unwrap().into(),
                path: first.next().unwrap().into(),
                body: bytes[end + 4..end + 4 + len].to_vec(),
            };
            let reply = handler(request);
            let body =
                json!({"status":"success","data":reply.data}).to_string();
            write!(socket,"HTTP/1.1 {} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",reply.status,body.len()+usize::from(reply.truncate)*20,body).unwrap();
        }
    });
    (url, thread)
}
pub(crate) async fn api(url: String) -> ApiClient {
    let api = ApiClient::new(url);
    api.set_token(Some(AuthToken {
        access_token: "fixture".into(),
        refresh_token: "fixture".into(),
        expires_in: 3600,
        session_id: Some(Uuid::from_u128(3)),
        device_session_id: Some(Uuid::from_u128(4)),
        user_id: Some(Uuid::from_u128(2)),
        scope: Default::default(),
    }))
    .await;
    api
}
pub(crate) fn presence() -> Value {
    json!({"incarnation":Uuid::from_u128(5),"device_session_id":Uuid::from_u128(4),"client_device_id":Uuid::from_u128(9),"device_name":"Fixture","platform":"iced","sequence":0,"expires_at":chrono::Utc::now()+chrono::Duration::seconds(30),"state":"fresh"})
}
pub(crate) fn read(path: &str, registered: bool) -> Value {
    match path {
        "/api/v1/companion/capabilities" => {
            json!({"version":1,"target_presence":true,"selection_grants":true,"command_actions":[],"transfer":false,"tv_code_login":false,"heartbeat_seconds":10,"presence_seconds":30,"grant_seconds":30,"max_receivers":8,"max_grants":8,"request_window_seconds":30,"max_receipts":256,"server_time":chrono::Utc::now()})
        }
        ferrex_core::api::routes::v1::native::CAPABILITIES => {
            json!({"schema_version":1,"server_id":Uuid::from_u128(1),"home":null,"history":null,"discovery_progress":null})
        }
        "/api/v1/companion/receivers/current" => {
            if registered {
                presence()
            } else {
                Value::Null
            }
        }
        path if path.ends_with("/enrollment") => {
            json!({"version":1,"receiver":presence(),"control_epoch":0,"local_sequence":0,"snapshot_sequence":null,"server_time":chrono::Utc::now()})
        }
        _ => panic!("unexpected route {path}"),
    }
}
fn disk_registration(
    root: &std::path::Path,
) -> super::super::journal::RegistrationRecord {
    let index: Vec<String> = serde_json::from_slice(
        &std::fs::read(root.join("index.json")).unwrap(),
    )
    .unwrap();
    let value: Value = serde_json::from_slice(
        &std::fs::read(root.join(&index[0]).join("state.json")).unwrap(),
    )
    .unwrap();
    assert!(value["payload"]["scope"]["incarnation"].is_null());
    serde_json::from_value(value["payload"]["registration"].clone()).unwrap()
}
#[tokio::test]
async fn receiver_enrollment_initial_post_is_durable_and_never_selects_or_autoplays()
 {
    for prepared_only in [false, true] {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("receiver");
        let disk = root.clone();
        let mut registered = false;
        let (url, server) = serve(5, move |request| {
            let data = if request.method == "POST" {
                assert_eq!(request.path, "/api/v1/companion/receivers");
                let saved = disk_registration(&disk);
                assert!(saved.dispatched && saved.receipt.is_none());
                assert_eq!(saved.bytes, request.body);
                let wire: RegisterReceiver =
                    serde_json::from_slice(&request.body).unwrap();
                assert_eq!(wire.request_id, saved.request_id);
                assert!(
                    wire.expected_incarnation.is_none()
                        && wire.supported_actions.is_empty()
                );
                registered = true;
                presence()
            } else {
                assert_eq!(request.method, "GET");
                read(&request.path, registered)
            };
            Reply {
                data,
                truncate: false,
                status: 200,
            }
        });
        let api = api(url).await;
        if prepared_only {
            let session = api.companion_session().await.unwrap();
            let identity = session.identity();
            let (journal, _) = Journal::open(
                root.clone(),
                Scope {
                    origin: identity.origin.clone(),
                    server_id: Uuid::from_u128(1),
                    account_id: identity.account_id,
                    auth_session_id: identity.auth_session_id,
                    device_session_id: identity.device_session_id,
                    incarnation: None,
                },
            )
            .await
            .unwrap();
            let wire = RegisterReceiver {
                request_id: Uuid::now_v7(),
                issued_at: chrono::Utc::now(),
                expected_incarnation: None,
                platform: ReceiverPlatform::Iced,
                protocol_version: 1,
                supported_actions: vec![],
            };
            let prepared = session.register(&wire).unwrap();
            journal
                .submit(
                    0,
                    Transition::RegistrationPrepared {
                        request_id: wire.request_id,
                        bytes: prepared.body().unwrap().to_vec(),
                    },
                )
                .unwrap()
                .finish()
                .await
                .unwrap();
            journal.close().await.unwrap();
        }
        let mut runtime = super::super::runtime::Runtime::enroll(
            api.companion_session().await.unwrap(),
            root.clone(),
        )
        .await
        .unwrap();
        server.join().unwrap();
        assert_eq!(runtime.identity().incarnation, Uuid::from_u128(5));
        assert_eq!(
            runtime.status(),
            super::super::runtime::RuntimeStatus::Ready
        );
        let saved = disk_registration(&root);
        assert_eq!(saved.receipt.unwrap().incarnation, Uuid::from_u128(5));
        runtime
            .revoke(&mut ferrex_player_playback::PlayerDomainState::default());
        assert!(runtime.take_retired_executor().is_none());
    }
}

#[tokio::test]
async fn receiver_enrollment_lost_ack_reopens_by_original_get_without_a_second_post()
 {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("receiver");
    let disk = root.clone();
    let seen = Arc::new(Mutex::new((0usize, None::<Uuid>)));
    let saved_seen = seen.clone();
    let mut registered = false;
    let (url, server) = serve(9, move |request| {
        let (data, truncate) = if request.method == "POST" {
            assert_eq!(request.path, "/api/v1/companion/receivers");
            let saved = disk_registration(&disk);
            assert!(saved.dispatched);
            assert_eq!(request.body, saved.bytes);
            let mut seen = saved_seen.lock().unwrap();
            seen.0 += 1;
            seen.1 = Some(saved.request_id);
            registered = true;
            (presence(), true)
        } else if request.path.starts_with("/api/v1/companion/registrations/") {
            assert_eq!(request.method, "GET");
            assert_eq!(
                request.path,
                format!(
                    "/api/v1/companion/registrations/{}",
                    saved_seen.lock().unwrap().1.unwrap()
                )
            );
            (presence(), false)
        } else {
            assert_eq!(request.method, "GET");
            (read(&request.path, registered), false)
        };
        Reply {
            data,
            truncate,
            status: 200,
        }
    });
    let api = api(url).await;
    assert!(
        super::super::runtime::Runtime::enroll(
            api.companion_session().await.unwrap(),
            root.clone()
        )
        .await
        .is_err()
    );
    let request_id = disk_registration(&root).request_id;
    let runtime = super::super::runtime::Runtime::enroll(
        api.companion_session().await.unwrap(),
        root.clone(),
    )
    .await
    .unwrap();
    server.join().unwrap();
    assert_eq!(seen.lock().unwrap().0, 1);
    assert_eq!(disk_registration(&root).request_id, request_id);
    assert_eq!(runtime.identity().incarnation, Uuid::from_u128(5));
}
#[tokio::test]
async fn receiver_enrollment_revocation_after_post_retains_uncertainty_without_a_runtime()
 {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("receiver");
    let disk = root.clone();
    let (reached, ready) = tokio::sync::oneshot::channel();
    let (resume, wait) = std::sync::mpsc::channel();
    let mut reached = Some(reached);
    let (url, server) = serve(4, move |request| {
        let data = if request.method == "POST" {
            assert!(disk_registration(&disk).dispatched);
            reached.take().unwrap().send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            presence()
        } else {
            read(&request.path, false)
        };
        Reply {
            data,
            truncate: false,
            status: 200,
        }
    });
    let api = api(url).await;
    let opened = super::super::runtime::Runtime::enroll(
        api.companion_session().await.unwrap(),
        root.clone(),
    );
    let revoke = async {
        ready.await.unwrap();
        api.invalidate_companion_sessions();
        resume.send(()).unwrap();
    };
    let (result, ()) = tokio::join!(opened, revoke);
    assert!(result.is_err());
    server.join().unwrap();
    let saved = disk_registration(&root);
    assert!(saved.dispatched && saved.receipt.is_none());
}

#[tokio::test]
async fn receiver_enrollment_definite_rejection_restarts_with_fresh_request_after_actual_absence()
 {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("receiver");
    let disk = root.clone();
    let history = Arc::new(Mutex::new(Vec::<RegisterReceiver>::new()));
    let seen = history.clone();
    let mut registered = false;
    let (url, server) = serve(9, move |request| {
        if request.method == "POST" {
            assert_eq!(request.path, "/api/v1/companion/receivers");
            let saved = disk_registration(&disk);
            assert!(saved.dispatched && saved.no_effect.is_none());
            assert_eq!(request.body, saved.bytes);
            let wire: RegisterReceiver =
                serde_json::from_slice(&request.body).unwrap();
            let mut seen = seen.lock().unwrap();
            seen.push(wire);
            if seen.len() == 1 {
                return Reply {
                    data: Value::Null,
                    truncate: false,
                    status: 409,
                };
            }
            assert_ne!(seen[0].request_id, seen[1].request_id);
            assert!(seen[1].issued_at >= seen[0].issued_at);
            registered = true;
            Reply {
                data: presence(),
                truncate: false,
                status: 200,
            }
        } else {
            assert_eq!(request.method, "GET");
            Reply {
                data: read(&request.path, registered),
                truncate: false,
                status: 200,
            }
        }
    });
    let api = api(url).await;
    assert!(
        super::super::runtime::Runtime::enroll(
            api.companion_session().await.unwrap(),
            root.clone()
        )
        .await
        .is_err()
    );
    let rejected = disk_registration(&root);
    assert_eq!(
        rejected.no_effect,
        Some(super::super::journal::RegistrationNoEffect::Rejected)
    );
    assert!(rejected.receipt.is_none());
    let runtime = super::super::runtime::Runtime::enroll(
        api.companion_session().await.unwrap(),
        root.clone(),
    )
    .await
    .unwrap();
    server.join().unwrap();
    assert_eq!(history.lock().unwrap().len(), 2);
    assert_eq!(runtime.identity().incarnation, Uuid::from_u128(5));
    let index: Vec<String> = serde_json::from_slice(
        &std::fs::read(root.join("index.json")).unwrap(),
    )
    .unwrap();
    let payload: Value = serde_json::from_slice(
        &std::fs::read(root.join(&index[0]).join("state.json")).unwrap(),
    )
    .unwrap();
    let archived: super::super::journal::RegistrationRecord =
        serde_json::from_value(
            payload["payload"]["closed_registrations"]
                [rejected.request_id.to_string()]
            .clone(),
        )
        .unwrap();
    assert_eq!(archived, rejected);
    assert!(disk_registration(&root).no_effect.is_none());
}
