//! Credential-at-upgrade transport. Credential refresh does not touch an open link.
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
pub struct Receiver(SplitStream<Socket>);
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
    url.set_path("/api/v1/remote");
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
    Ok((Sender(tx), Receiver(rx)))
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
