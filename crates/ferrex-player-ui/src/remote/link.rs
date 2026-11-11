use super::{Message, Owner};
use crate::{common::messages::DomainMessage, state::State};
use ferrex_player_api::api_client::StreamEnd;
use ferrex_remote_core::wire::*;
use futures::SinkExt;
use iced::Subscription;
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
    time::Duration,
};
use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;
#[derive(Clone)]
struct Connection {
    epoch: u64,
    run: Uuid,
    token: u64,
    api: ferrex_player_api::ApiClient,
    rx: Arc<Mutex<mpsc::Receiver<ClientFrame>>>,
}
impl Hash for Connection {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.epoch.hash(h);
        self.run.hash(h);
        self.token.hash(h);
    }
}
/// The remote link, while network actions are allowed (D6). Each run
/// connects once: it never retries on its own timer. It ends with `Ended`
/// naming why, and the connection host runs it again.
pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    if !state.is_authenticated || state.endpoint.draining() {
        return Subscription::none();
    }
    let Owner { run, rx, .. } = &state.remote;
    let tick = iced::time::every(Duration::from_millis(10))
        .map(|_| DomainMessage::Remote(Message::Tick));
    let Some(token) =
        state.connection.stream(crate::connection::Stream::Remote)
    else {
        return tick;
    };
    let data = Connection {
        epoch: state.connection.epoch(),
        run: *run,
        token,
        api: state.companion_api.clone(),
        rx: rx.clone(),
    };
    Subscription::batch([
        tick,
        Subscription::run_with(data, |data| {
            let data = data.clone();
            iced::stream::channel(64, async move |mut output| {
                let mut outgoing = data.rx.lock().await;
                while outgoing.try_recv().is_ok() {}
                let (mut tx, mut rx) = match ferrex_player_api::remote::connect(&data.api).await {
                    Ok(link) => link,
                    Err(end) => { let _ = output.send(Message::Ended(end)).await; return; }
                };
                if output.send(Message::Connected).await.is_err() { return; }
                loop {
                    tokio::select! {
                        frame = outgoing.recv() => { let Some(frame) = frame else { return; }; if tx.send(&frame).await.is_err() { break; } }
                        frame = rx.next() => { match frame { Ok(frame) => { if output.send(Message::Wire { frame, received: std::time::Instant::now() }).await.is_err() { return; } }, Err(_) => break } }
                    }
                }
                if output.send(Message::Disconnected).await.is_err() { return; }
                let _ = output.send(Message::Ended(StreamEnd::Unreachable)).await;
            })
        }).with(*run).map(|(run,message)| DomainMessage::Remote(Message::Transport { run, message: Box::new(message) })),
    ])
}
