//! Credential-at-upgrade transport. Credential refresh does not touch an open link.
use crate::ApiClient;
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
pub async fn connect(api: &ApiClient) -> Result<(Sender, Receiver), ()> {
    let token = api.get_token().await.ok_or(())?;
    let mut url = reqwest::Url::parse(api.base_url()).map_err(|_| ())?;
    let scheme = match url.scheme() {
        "https" => "wss",
        "http" => "ws",
        _ => return Err(()),
    };
    url.set_scheme(scheme).map_err(|_| ())?;
    url.set_path("/api/v1/remote");
    url.set_query(None);
    url.set_fragment(None);
    let mut request = url.as_str().into_client_request().map_err(|_| ())?;
    request.headers_mut().insert(
        "Authorization",
        format!("Bearer {}", token.access_token)
            .parse()
            .map_err(|_| ())?,
    );
    let mut config =
        tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default();
    config.max_message_size = Some(ferrex_remote_core::wire::MAX_MESSAGE_BYTES);
    config.max_frame_size = Some(ferrex_remote_core::wire::MAX_MESSAGE_BYTES);
    let (socket, _) = tokio::time::timeout(
        // The existing foreground application-presence bound also bounds an upgrade.
        Duration::from_secs(15),
        tokio_tungstenite::connect_async_with_config(
            request,
            Some(config),
            false,
        ),
    )
    .await
    .map_err(|_| ())?
    .map_err(|_| ())?;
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
