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
