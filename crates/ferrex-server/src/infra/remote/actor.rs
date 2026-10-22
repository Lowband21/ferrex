use ferrex_remote_core::{Effect, Event, HubCore, LinkId, Now, wire::*};
use std::{
    collections::{BTreeMap, VecDeque},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct RemoteHub {
    tx: mpsc::Sender<Input>,
    shutdown: CancellationToken,
    clock: Instant,
}
#[derive(Debug)]
enum Input {
    Attach {
        link: LinkId,
        key: DeviceKey,
        hello: Hello,
        output: Output,
    },
    Event(Event),
    RevokeAccount(Uuid),
    OverflowAll,
}
#[derive(Debug)]
struct Output {
    key: DeviceKey,
    commands: mpsc::Sender<ServerFrame>,
    roster: watch::Sender<Option<Roster>>,
    terminal: watch::Sender<Option<ErrorCode>>,
}
pub struct Incoming {
    pub commands: mpsc::Receiver<ServerFrame>,
    pub roster: watch::Receiver<Option<Roster>>,
    pub terminal: watch::Receiver<Option<ErrorCode>>,
}
impl RemoteHub {
    pub fn spawn() -> Self {
        let (tx, rx) = mpsc::channel(256);
        let shutdown = CancellationToken::new();
        let clock = Instant::now();
        tokio::spawn(run(rx, shutdown.clone(), clock));
        Self {
            tx,
            shutdown,
            clock,
        }
    }
    pub fn observe_revocations(
        &self,
        mut events: tokio::sync::broadcast::Receiver<
            crate::application::auth::AuthRevocation,
        >,
    ) {
        let hub = self.clone();
        tokio::spawn(async move {
            use crate::application::auth::AuthRevocation;
            loop {
                match events.recv().await {
                    Ok(AuthRevocation::Account(user)) => {
                        hub.revoke_account(user).await
                    }
                    Ok(AuthRevocation::Device { account, client }) => {
                        hub.event(Event::Revoke {
                            key: DeviceKey {
                                account_id: account,
                                client_device_id: client,
                            },
                        })
                        .await;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        break;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(
                        _,
                    )) => {
                        let _ = hub.tx.send(Input::OverflowAll).await;
                    }
                }
            }
        });
    }
    pub fn now_us(&self) -> u64 {
        self.clock.elapsed().as_micros() as u64
    }
    pub fn shutdown(&self) {
        self.shutdown.cancel();
    }
    pub async fn event(&self, event: Event) -> bool {
        self.tx.send(Input::Event(event)).await.is_ok()
    }
    pub async fn revoke_account(&self, user: Uuid) {
        let _ = self.tx.send(Input::RevokeAccount(user)).await;
    }
    pub async fn attach(
        &self,
        link: LinkId,
        key: DeviceKey,
        hello: Hello,
    ) -> Option<Incoming> {
        let (commands, rx) = mpsc::channel(64);
        let (roster, roster_rx) = watch::channel(None);
        let (terminal, terminal_rx) = watch::channel(None);
        self.tx
            .send(Input::Attach {
                link,
                key,
                hello,
                output: Output {
                    key,
                    commands,
                    roster,
                    terminal,
                },
            })
            .await
            .ok()?;
        Some(Incoming {
            commands: rx,
            roster: roster_rx,
            terminal: terminal_rx,
        })
    }
}
async fn run(
    mut rx: mpsc::Receiver<Input>,
    shutdown: CancellationToken,
    clock: Instant,
) {
    let mut core = HubCore::new(Uuid::new_v4());
    let mut outputs = BTreeMap::<LinkId, Output>::new();
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    loop {
        let stopping;
        let now = Now {
            us: clock.elapsed().as_micros() as u64,
            unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
        };
        let events = tokio::select! {
            biased;
            _ = shutdown.cancelled() => { stopping = true; vec![Event::Shutdown] }
            input = rx.recv() => {
                stopping = false;
                match input {
                    Some(Input::Attach { link, key, hello, output }) => {
                        // A link consumes a core device slot. Reject excess sockets without retaining them.
                        if outputs.len() >= 64 && !outputs.values().any(|old| old.key == key) {
                            output.terminal.send_replace(Some(ErrorCode::Overflow));
                            continue;
                        }
                        outputs.insert(link, output);
                        vec![Event::Connect { key, link, hello }]
                    }
                    Some(Input::Event(event)) => {
                        if let Event::Lost { link } = &event { outputs.remove(link); }
                        vec![event]
                    },
                    Some(Input::OverflowAll) => outputs.keys().map(|link| Event::Overflow { link: *link }).collect(),
                    Some(Input::RevokeAccount(user)) => outputs.values().filter(|o| o.key.account_id == user).map(|o| Event::Revoke { key: o.key }).collect(),
                    None => break,
                }
            }
            _ = tick.tick() => { stopping = false; vec![Event::Tick] }
        };
        let mut events = VecDeque::from(events);
        while let Some(event) = events.pop_front() {
            // Read time after waiting, so deadlines and Ping presence use receipt time.
            let now = Now {
                us: clock.elapsed().as_micros() as u64,
                ..now
            };
            for effect in core.step(event, now) {
                match effect {
                    Effect::Send {
                        link,
                        frame: ServerFrame::Error { code },
                    } => {
                        if let Some(out) = outputs.get(&link) {
                            out.terminal.send_replace(Some(code));
                        }
                    }
                    Effect::Send {
                        frame: ServerFrame::Pong { .. },
                        ..
                    } => {} // Inline link timestamps.
                    Effect::Send { link, frame } => {
                        if let Some(out) = outputs.get(&link) {
                            if out.commands.try_send(frame).is_err() {
                                out.terminal
                                    .send_replace(Some(ErrorCode::Overflow));
                                events.push_back(Event::Overflow { link });
                            }
                        }
                    }
                    Effect::Roster { link, roster } => {
                        if let Some(out) = outputs.get(&link) {
                            out.roster.send_replace(Some(roster));
                        }
                    }
                    Effect::Close { link } => {
                        outputs.remove(&link);
                    }
                }
            }
        }
        if stopping {
            break;
        }
    }
}
