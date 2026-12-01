//! Connection-bound live transport. Reconnection is owned by the application;
//! this transport never replays an input or retains an execution request.
use super::{CompanionError, CompanionSession, Delivery, Failure, Result};
use ferrex_core::api::types::companion::live::{
    ClientMessage, PATH, ServerMessage,
};
use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest},
};
type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;
pub struct Sender {
    session: CompanionSession,
    socket: SplitSink<Socket, Message>,
}
#[derive(Debug)]
pub enum ReceiverEvent {
    Message(ServerMessage),
    Closed,
}

pub struct Receiver {
    session: CompanionSession,
    socket: SplitStream<Socket>,
}
fn transport() -> CompanionError {
    CompanionError::new(Failure::Transport, Delivery::Uncertain)
}

pub async fn connect(session: CompanionSession) -> Result<(Sender, Receiver)> {
    session.check_current()?;
    let mut url = reqwest::Url::parse(&session.publication.base_url)
        .map_err(|_| transport())?;
    let scheme = match url.scheme() {
        "https" => "wss",
        "http" => "ws",
        _ => return Err(transport()),
    };
    url.set_scheme(scheme).map_err(|_| transport())?;
    url.set_path(&format!("{}{PATH}", url.path().trim_end_matches('/')));
    url.set_query(None);
    url.set_fragment(None);
    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|_| transport())?;
    request.headers_mut().insert(
        "Authorization",
        format!("Bearer {}", session.publication.access)
            .parse()
            .map_err(|_| transport())?,
    );
    let mut config =
        tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default();
    config.max_message_size = Some(64 * 1024);
    config.max_frame_size = Some(64 * 1024);
    let (socket, _) = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        tokio_tungstenite::connect_async_with_config(
            request,
            Some(config),
            false,
        ),
    )
    .await
    .map_err(|_| transport())?
    .map_err(|_| transport())?;
    session.check_current()?;
    let (sender, receiver) = socket.split();
    Ok((
        Sender {
            session: session.clone(),
            socket: sender,
        },
        Receiver {
            session,
            socket: receiver,
        },
    ))
}
impl Sender {
    pub async fn send(&mut self, message: &ClientMessage) -> Result<()> {
        self.session.check_current()?;
        let text = serde_json::to_string(message).map_err(|_| transport())?;
        if text.len() > 64 * 1024 {
            return Err(transport());
        }
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            self.socket.send(Message::Text(text.into())),
        )
        .await
        .map_err(|_| transport())?
        .map_err(|_| transport())
    }
}
impl Receiver {
    pub async fn next(&mut self) -> Result<ServerMessage> {
        match self.next_event().await? {
            ReceiverEvent::Message(message) => Ok(message),
            ReceiverEvent::Closed => Err(transport()),
        }
    }
    /// A normal remote close is distinct from failed TLS/HTTP/IO negotiation.
    /// Applications may use it for one compatibility probe without permanently
    /// downgrading after an unrelated connection failure.
    pub async fn next_event(&mut self) -> Result<ReceiverEvent> {
        loop {
            self.session.check_current()?;
            match tokio::time::timeout(
                std::time::Duration::from_secs(30),
                self.socket.next(),
            )
            .await
            .map_err(|_| transport())?
            {
                Some(Ok(Message::Text(text))) => {
                    self.session.check_current()?;
                    return serde_json::from_str(&text)
                        .map(ReceiverEvent::Message).map_err(|_| transport());
                }
                Some(Ok(Message::Close(frame))) if frame.as_ref().is_none_or(|frame| {
                    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
                    matches!(frame.code, CloseCode::Normal | CloseCode::Away | CloseCode::Unsupported)
                }) => return Ok(ReceiverEvent::Closed),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                _ => return Err(transport()),
            }
        }
    }
}
