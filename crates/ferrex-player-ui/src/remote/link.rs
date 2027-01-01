use super::{Message, Owner};
use crate::{common::messages::DomainMessage, state::State};
use ferrex_player_api::api_client::StreamEnd;
use ferrex_remote_core::wire::*;
use futures::SinkExt;
use iced::Subscription;
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
    time::{Duration, Instant},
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
// Each message delivered by Iced invalidates the view. Keep the precise
// clock for playback and remote operations, but don't wake a still library
// a hundred times per second just to check the next ping deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Clock {
    Idle,
    Ping(Instant),
    Running,
}

fn clock(state: &State) -> Clock {
    let remote = &state.remote;
    let player = &state.domains.player.state;
    // The native shell handles repeat and focus from SDL events. A still
    // television should sleep until the next ping. Keep the fast clock for
    // every active session, pending operation and controller interaction.
    if (state.interface_mode.is_tenfoot()
        && !crate::domains::ui::views::tenfoot::NATIVE_TV)
        || player.playback_snapshot().is_some()
        || player.is_loading_video
        || player.is_resolving_stream_url
        || remote.pending.is_some()
        || !remote.queue.is_empty()
        || remote.fade.is_some()
        || remote.template.is_some()
        || remote.state.session.is_some()
        || remote.continuation.is_some()
        || remote.source_exit.is_some()
        || super::controller::needs_tick(state)
        || super::party::needs_tick(state)
    {
        return Clock::Running;
    }
    if !remote.linked || remote.you.is_none() {
        return Clock::Idle;
    }
    match remote.last_ping {
        Some(last) => {
            let ping = last + super::IDLE_PING_INTERVAL;
            let at = super::controller::selection_deadline(state)
                .map_or(ping, |until| until.min(ping));
            Clock::Ping(at)
        }
        None => Clock::Running,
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
    // Key the timer by the absolute deadline, independent of the socket.
    // Input neither postpones pings nor reconnects the remote transport.
    let tick = match clock(state) {
        Clock::Idle => Subscription::none(),
        Clock::Ping(deadline) => Subscription::run_with(deadline, |deadline| {
            let at = *deadline;
            futures::stream::once(async move {
                tokio::time::sleep_until(at.into()).await;
                DomainMessage::Remote(Message::Tick)
            })
        }),
        Clock::Running => iced::time::every(Duration::from_millis(10))
            .map(|_| DomainMessage::Remote(Message::Tick)),
    };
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::{IDLE_PING_INTERVAL, tests::command, tick};

    #[tokio::test]
    async fn browsing_preserves_ping_deadline_and_wakes_for_remote_work() {
        let mut state = State::new("http://127.0.0.1:9/idle".into());
        assert_eq!(clock(&state), Clock::Idle);
        state.remote.linked = true;
        state.remote.you = Some(DeviceKey {
            client_device_id: Uuid::new_v4(),
            account_id: Uuid::new_v4(),
        });
        assert_eq!(clock(&state), Clock::Running);
        let _ = tick(&mut state);
        let deadline = state.remote.last_ping.unwrap() + IDLE_PING_INTERVAL;
        assert!(matches!(
            state.remote.rx.lock().await.try_recv(),
            Ok(ClientFrame::Ping { .. })
        ));
        assert_eq!(clock(&state), Clock::Ping(deadline));

        // A stale flag without a source must not force a 100 Hz tick.
        state.remote.controller.queue_open = true;
        assert_eq!(clock(&state), Clock::Ping(deadline));
        let frames: Vec<ServerFrame> =
            serde_json::from_str(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../fixtures/remote/server-v1.json"
            )))
            .unwrap();
        let roster = frames
            .into_iter()
            .find_map(|message| match message {
                ServerFrame::Roster(r) => Some(r),
                _ => None,
            })
            .unwrap();
        let key = roster
            .devices
            .iter()
            .find(|d| d.state.session.is_some())
            .unwrap()
            .key;
        state.remote.you = Some(DeviceKey {
            client_device_id: Uuid::new_v4(),
            ..key
        });
        state.remote.boot = roster.boot_id;
        let _ = crate::remote::update(
            &mut state,
            Message::Wire {
                received: Instant::now(),
                frame: ServerFrame::Roster(roster),
            },
        );
        assert!(crate::remote::controller::queue_is_open(&state));
        assert_eq!(clock(&state), Clock::Running);
        state.remote.controller.queue_open = false;
        assert_eq!(clock(&state), Clock::Ping(deadline));

        state.remote.linked = false;
        assert_eq!(clock(&state), Clock::Idle);
        state.domains.player.state.is_resolving_stream_url = true;
        assert_eq!(clock(&state), Clock::Running);
        state.domains.player.state.is_resolving_stream_url = false;
        state
            .remote
            .queue
            .push_back(command(CommandBody::Volume { ppm: 400_000 }));
        assert_eq!(clock(&state), Clock::Running);
    }
}
