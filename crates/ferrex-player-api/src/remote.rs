//! Credential-at-upgrade transport. Credential refresh does not touch an open link.
use crate::live_reader::LiveReader;
use crate::{ApiClient, api_client::StreamEnd};
use ferrex_remote_core::wire::{ClientFrame, ServerFrame};
use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use std::time::Duration;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest},
};
type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;
pub struct Sender(SplitSink<Socket, Message>);
pub struct Receiver(LiveReader<SplitStream<Socket>>);
/// Open the link once. A failure says what the connection lifecycle can
/// check (D6): no answer or a transient status is `Unreachable`, a 401 on the
/// token still current `Unauthorized`, anything else `Refused`.
pub async fn connect(api: &ApiClient) -> Result<(Sender, Receiver), StreamEnd> {
    use tokio_tungstenite::tungstenite::Error;
    let token = api.get_token().await.ok_or(StreamEnd::Refused)?;
    let mut url =
        reqwest::Url::parse(api.base_url()).map_err(|_| StreamEnd::Refused)?;
    let scheme = match url.scheme() {
        "https" => "wss",
        "http" => "ws",
        _ => return Err(StreamEnd::Refused),
    };
    url.set_scheme(scheme).map_err(|_| StreamEnd::Refused)?;
    url.set_path(&format!(
        "{}/api/v1/remote",
        url.path().trim_end_matches('/')
    ));
    url.set_query(None);
    url.set_fragment(None);
    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|_| StreamEnd::Refused)?;
    request.headers_mut().insert(
        "Authorization",
        format!("Bearer {}", token.access_token)
            .parse()
            .map_err(|_| StreamEnd::Refused)?,
    );
    let mut config =
        tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default();
    config.max_message_size = Some(ferrex_remote_core::wire::MAX_MESSAGE_BYTES);
    config.max_frame_size = Some(ferrex_remote_core::wire::MAX_MESSAGE_BYTES);
    let upgrade = tokio::time::timeout(
        // The existing foreground application-presence bound also bounds an upgrade.
        Duration::from_secs(15),
        tokio_tungstenite::connect_async_with_config(
            request,
            Some(config),
            false,
        ),
    )
    .await
    .map_err(|_| StreamEnd::Unreachable)?;
    let socket = match upgrade {
        Ok((socket, _)) => socket,
        Err(Error::Http(response)) => {
            return Err(match response.status().as_u16() {
                401 => {
                    let current = api.get_token().await;
                    if current.is_some_and(|current| {
                        current.access_token == token.access_token
                    }) {
                        StreamEnd::Unauthorized
                    } else {
                        StreamEnd::Refused
                    }
                }
                408 | 429 | 500..=599 => StreamEnd::Unreachable,
                _ => StreamEnd::Refused,
            });
        }
        Err(Error::Io(_) | Error::ConnectionClosed | Error::AlreadyClosed) => {
            return Err(StreamEnd::Unreachable);
        }
        Err(_) => return Err(StreamEnd::Refused),
    };
    let (tx, rx) = socket.split();
    // The foreground device pings every five seconds. Three missed
    // intervals match the remote service's own presence limit.
    Ok((
        Sender(tx),
        Receiver(LiveReader::new(rx, Duration::from_secs(15))),
    ))
}
impl Sender {
    pub async fn send(&mut self, frame: &ClientFrame) -> Result<(), ()> {
        let text = serde_json::to_string(frame).map_err(|_| ())?;
        if text.len() > ferrex_remote_core::wire::MAX_MESSAGE_BYTES {
            return Err(());
        }
        tokio::time::timeout(
            Duration::from_secs(5),
            self.0.send(Message::Text(text.into())),
        )
        .await
        .map_err(|_| ())?
        .map_err(|_| ())
    }
}
impl Receiver {
    pub async fn next(&mut self) -> Result<ServerFrame, ()> {
        loop {
            match self.0.next().await {
                Some(Ok(Message::Text(text))) => {
                    return serde_json::from_str(&text).map_err(|_| ());
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                _ => return Err(()),
            }
        }
    }
}

#[cfg(test)]
mod direct_route_tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio_tungstenite::tungstenite::handshake::server::{
        Request, Response,
    };

    #[tokio::test]
    async fn upgrades_keep_bridge_prefix_while_companion_identity_keeps_the_pin()
     {
        // Local HTTP facade fixture: QUIC and pin checks are exercised by
        // ferrex-connect's real-socket integration suite.
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let prefix = format!("/__ferrex_connect/{}", "a".repeat(43));
        let route =
            format!("http://{}{}", listener.local_addr().unwrap(), prefix);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        let server = tokio::spawn(async move {
            let mut sockets = Vec::new();
            for _ in 0..2 {
                let (socket, _) = listener.accept().await.unwrap();
                let captured = captured.clone();
                sockets.push(
                    tokio_tungstenite::accept_hdr_async(
                        socket,
                        move |request: &Request, response: Response| {
                            assert_eq!(
                                request.headers()["Authorization"],
                                "Bearer fixture"
                            );
                            captured
                                .lock()
                                .unwrap()
                                .push(request.uri().path().to_owned());
                            Ok(response)
                        },
                    )
                    .await
                    .unwrap(),
                );
            }
            std::future::pending::<()>().await;
        });
        let profile = crate::ServerProfile::Direct {
            descriptor: crate::ConnectionDescriptor {
                version: 1,
                server_id: uuid::Uuid::new_v4(),
                endpoint_key: "11".repeat(32),
                addresses: vec!["127.0.0.1:9".into()],
                directory_url: None,
                relay_url: None,
            },
        };
        let api = ApiClient::for_profile(&profile, route).unwrap();
        api.set_token(Some(ferrex_core::player_prelude::AuthToken {
            access_token: "fixture".into(),
            refresh_token: "fixture-refresh".into(),
            expires_in: 900,
            user_id: Some(uuid::Uuid::new_v4()),
            session_id: Some(uuid::Uuid::new_v4()),
            device_session_id: Some(uuid::Uuid::new_v4()),
            scope: ferrex_core::domain::users::auth::domain::value_objects::SessionScope::Full,
        }))
        .await;
        let _remote = connect(&api).await.unwrap();
        let companion = api.companion_session().await.unwrap();
        assert_eq!(
            companion.identity().origin,
            profile.identity_key().unwrap()
        );
        let _live = crate::companion::live::connect(companion).await.unwrap();
        let expected = vec![
            format!("{prefix}/api/v1/remote"),
            format!(
                "{prefix}{}",
                ferrex_core::api::types::companion::live::PATH
            ),
        ];
        assert_eq!(*requests.lock().unwrap(), expected);
        api.retire_endpoint();
        assert!(api.companion_session().await.is_err());
        server.abort();
    }
}
