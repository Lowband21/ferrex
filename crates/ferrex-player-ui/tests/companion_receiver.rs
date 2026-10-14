//! Compile the exact owner-applied UI feature without changing another owner's
//! domain registration. Scoped loopback fixtures; no live enrollment/account.
#[path = "../src/domains/companion_receiver/mod.rs"]
mod receiver;

// Standalone consumer of the released 110bc39b endpoint type. Foundation owns
// its root registration; this test-only four-value shape lets the exact callable
// receiver method compile without importing or modifying those shared roots.
mod endpoint {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum DrainStatus {
        Pending,
        ExecutorDrained,
        NoExecutorJoined,
        Refused,
    }
}

use ferrex_core::player_prelude::AuthToken;
use ferrex_player_api::ApiClient;
use ferrex_player_playback::{
    PlayerDomainState, companion_receiver::ReceiverRejection,
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
};
use uuid::Uuid;

fn fixture(platform: &str) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let platform = platform.to_owned();
    let join = thread::spawn(move || {
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            while !request.windows(4).any(|s| s == b"\r\n\r\n") {
                let mut bytes = [0; 4096];
                let count = stream.read(&mut bytes).unwrap();
                assert!(count > 0);
                request.extend_from_slice(&bytes[..count]);
            }
            let request = String::from_utf8(request).unwrap();
            assert!(
                request.starts_with("GET "),
                "scope capture cannot enroll or mutate"
            );
            let path = request.split_whitespace().nth(1).unwrap();
            let data: Value = match path {
                "/api/v1/companion/capabilities" => {
                    json!({ "version":1, "target_presence":true, "selection_grants":true, "command_actions":[], "transfer":false, "tv_code_login":false, "heartbeat_seconds":10, "presence_seconds":30, "grant_seconds":30, "max_receivers":8, "max_grants":8, "request_window_seconds":30, "max_receipts":256, "server_time":"2026-10-14T00:00:00Z" })
                }
                ferrex_core::api::routes::v1::native::CAPABILITIES => {
                    json!({ "schema_version":1, "server_id":Uuid::from_u128(4), "home":null, "history":null, "discovery_progress":null })
                }
                "/api/v1/companion/receivers/current" => {
                    json!({ "incarnation":Uuid::from_u128(5), "device_session_id":Uuid::from_u128(2), "client_device_id":Uuid::from_u128(6), "device_name":"test receiver", "platform":platform, "sequence":1, "expires_at":"2026-10-14T00:00:30Z", "state":"fresh" })
                }
                _ => panic!("unexpected read {path}"),
            };
            let body = json!({"status":"success", "data":data}).to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        }
    });
    (url, join)
}

async fn client(url: String) -> ApiClient {
    let client = ApiClient::new(url);
    client
        .set_token(Some(AuthToken {
            access_token: "fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 3600,
            session_id: Some(Uuid::from_u128(1)),
            device_session_id: Some(Uuid::from_u128(2)),
            user_id: Some(Uuid::from_u128(3)),
            scope: Default::default(),
        }))
        .await;
    client
}

#[tokio::test]
async fn companion_receiver_retains_one_identity_and_revokes_at_local_intent() {
    let (url, server) = fixture("iced");
    let api = client(url).await;
    let mut receiver =
        receiver::Receiver::capture(api.companion_session().await.unwrap())
            .await
            .unwrap();
    server.join().unwrap();
    let identity = receiver.identity().clone();
    assert_eq!(receiver.identity(), &identity);
    assert_eq!(identity.incarnation, Uuid::from_u128(5));
    let mut player = PlayerDomainState::default();
    assert_eq!(
        receiver.readback(&mut player),
        Err(ReceiverRejection::Unavailable)
    );
    receiver.revoke(&mut player);
    assert_eq!(
        receiver.check_current(),
        Err(ReceiverRejection::BindingChanged)
    );
    assert_eq!(
        receiver.identity(),
        &identity,
        "revoke must not auto-reconnect as a new device"
    );
}

#[tokio::test]
async fn companion_receiver_captured_credentials_do_not_follow_refresh_or_server_replacement()
 {
    for refresh in [true, false] {
        let (url, server) = fixture("iced");
        let api = client(url).await;
        let receiver =
            receiver::Receiver::capture(api.companion_session().await.unwrap())
                .await
                .unwrap();
        server.join().unwrap();
        if refresh {
            let mut token = api.get_token().await.unwrap();
            token.access_token = "replacement-fixture".into();
            api.set_refreshed_token(token).await;
        } else {
            api.invalidate_companion_sessions();
        }
        assert_eq!(
            receiver.check_current(),
            Err(ReceiverRejection::BindingChanged)
        );
    }
}

#[tokio::test]
async fn companion_receiver_cannot_adopt_a_different_platform_presence() {
    let (url, server) = fixture("android_tv");
    let api = client(url).await;
    assert!(matches!(
        receiver::Receiver::capture(api.companion_session().await.unwrap())
            .await,
        Err(ReceiverRejection::Unavailable)
    ));
    server.join().unwrap();
}
