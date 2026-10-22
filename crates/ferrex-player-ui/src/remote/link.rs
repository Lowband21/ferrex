use super::{Message, Owner};
use crate::{common::messages::DomainMessage, state::State};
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
    endpoint: Uuid,
    run: Uuid,
    api: ferrex_player_api::ApiClient,
    rx: Arc<Mutex<mpsc::Receiver<ClientFrame>>>,
}
impl Hash for Connection {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.endpoint.hash(h);
        self.run.hash(h);
    }
}
pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    if !state.is_authenticated || state.endpoint.retiring {
        return Subscription::none();
    }
    let Owner { run, rx, .. } = &state.remote;
    let data = Connection {
        endpoint: state.endpoint.generation,
        run: *run,
        api: state.companion_api.clone(),
        rx: rx.clone(),
    };
    Subscription::batch([
        iced::time::every(Duration::from_millis(10)).map(|_| DomainMessage::Remote(Message::Tick)),
        Subscription::run_with(data, |data| {
            let data = data.clone();
            iced::stream::channel(64, async move |mut output| {
                let mut outgoing = data.rx.lock().await;
                loop {
                    while outgoing.try_recv().is_ok() {}
                    let Ok((mut tx, mut rx)) = ferrex_player_api::remote::connect(&data.api).await else { tokio::time::sleep(Duration::from_secs(1)).await; continue; };
                    if output.send(Message::Connected).await.is_err() { return; }
                    loop {
                        tokio::select! {
                            frame = outgoing.recv() => { let Some(frame) = frame else { return; }; if tx.send(&frame).await.is_err() { break; } }
                            frame = rx.next() => { match frame { Ok(frame) => { if output.send(Message::Wire { frame, received: std::time::Instant::now() }).await.is_err() { return; } }, Err(_) => break } }
                        }
                    }
                    if output.send(Message::Disconnected).await.is_err() { return; }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            })
        }).with(*run).map(|(run,message)| DomainMessage::Remote(Message::Transport { run, message: Box::new(message) })),
    ])
}
