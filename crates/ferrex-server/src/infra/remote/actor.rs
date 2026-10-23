use ferrex_remote_core::{Effect, Event, HubCore, LinkId, Now, wire::*};
use std::sync::{Arc, Mutex};
use std::{
    collections::{BTreeMap, VecDeque},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Notify, Semaphore, mpsc, watch};
type SecurityLinks =
    Arc<Mutex<BTreeMap<LinkId, (DeviceKey, watch::Sender<Option<ErrorCode>>)>>>;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct RemoteHub {
    tx: mpsc::Sender<Input>,
    security: SecurityLinks,
    revoked: Arc<Notify>,
    shutdown: CancellationToken,
    clock: Instant,
    pub(super) serialization: Arc<Semaphore>,
    #[cfg(test)]
    attach_entered: Option<Arc<Notify>>,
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
}
#[derive(Debug)]
struct Output {
    key: DeviceKey,
    commands: mpsc::Sender<ServerFrame>,
    roster: watch::Sender<Option<Roster>>,
    terminal: watch::Sender<Option<ErrorCode>>,
}
/// Owns the bounded auth observation from before final eligibility through socket close.
pub(super) struct Registration {
    pub link: LinkId,
    pub key: DeviceKey,
    pub terminal: watch::Sender<Option<ErrorCode>>,
    pub observed: watch::Receiver<Option<ErrorCode>>,
    security: SecurityLinks,
}
impl Drop for Registration {
    fn drop(&mut self) {
        self.security.lock().unwrap().remove(&self.link);
    }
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
        let security = SecurityLinks::default();
        let revoked = Arc::new(Notify::new());
        tokio::spawn(run(
            rx,
            security.clone(),
            revoked.clone(),
            shutdown.clone(),
            clock,
        ));
        Self {
            tx,
            security,
            revoked,
            shutdown,
            clock,
            serialization: Arc::new(Semaphore::new(64)),
            #[cfg(test)]
            attach_entered: None,
        }
    }
    #[cfg(test)]
    pub(super) fn congested_for_test() -> (Self, impl Send, Arc<Notify>) {
        let (tx, rx) = mpsc::channel(1);
        tx.try_send(Input::Event(Event::Tick)).unwrap();
        let entered = Arc::new(Notify::new());
        (
            Self {
                tx,
                security: SecurityLinks::default(),
                revoked: Arc::new(Notify::new()),
                shutdown: CancellationToken::new(),
                clock: Instant::now(),
                serialization: Arc::new(Semaphore::new(64)),
                attach_entered: Some(entered.clone()),
            },
            rx,
            entered,
        )
    }
    pub fn observe_revocations(
        &self,
        events: ferrex_core::domain::users::auth::domain::services::AuthRevocations,
    ) {
        let security = Arc::downgrade(&self.security);
        let revoked = Arc::downgrade(&self.revoked);
        // A committed event synchronously marks each matching link's existing
        // terminal watch. Notify coalesces wakeups; the marks cannot be dropped
        // or overwritten by a saturated ordinary queue, and storage is link-bounded.
        events.observe(Arc::new(move |event| {
            let (Some(security), Some(revoked)) =
                (security.upgrade(), revoked.upgrade())
            else {
                return;
            };
            for (key, terminal) in security.lock().unwrap().values() {
                if key.account_id == event.account
                    && key.client_device_id == event.client
                {
                    terminal.send_replace(Some(ErrorCode::Revoked));
                }
            }
            revoked.notify_one();
        }));
    }

    pub fn now_us(&self) -> u64 {
        self.clock.elapsed().as_micros() as u64
    }
    pub async fn cancelled(&self) {
        self.shutdown.cancelled().await
    }
    pub fn shutdown(&self) {
        self.shutdown.cancel();
    }
    pub async fn event(&self, event: Event) -> bool {
        self.tx.send(Input::Event(event)).await.is_ok()
    }
    pub async fn revoke_account(&self, user: Uuid) {
        for (key, terminal) in self.security.lock().unwrap().values() {
            if key.account_id == user {
                terminal.send_replace(Some(ErrorCode::Revoked));
            }
        }
        self.revoked.notify_one();
    }
    pub(super) fn register(&self, key: DeviceKey) -> Registration {
        let link = LinkId(Uuid::new_v4());
        let (terminal, observed) = watch::channel(None);
        let mut links = self.security.lock().unwrap();
        if links.len() >= 65 {
            terminal.send_replace(Some(ErrorCode::Overflow));
        } else {
            links.insert(link, (key, terminal.clone()));
        }
        Registration {
            link,
            key,
            terminal,
            observed,
            security: self.security.clone(),
        }
    }
    pub(super) async fn attach(
        &self,
        registration: &Registration,
        hello: Hello,
    ) -> Option<Incoming> {
        let link = registration.link;
        let key = registration.key;
        let (commands, rx) = mpsc::channel(64);
        let (roster, roster_rx) = watch::channel(None);
        let terminal = registration.terminal.clone();
        let terminal_rx = registration.observed.clone();
        if terminal.borrow().is_some() {
            return Some(Incoming {
                commands: rx,
                roster: roster_rx,
                terminal: terminal_rx,
            });
        }
        #[cfg(test)]
        if let Some(entered) = &self.attach_entered {
            entered.notify_one();
        }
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
    security: SecurityLinks,
    revoked: Arc<Notify>,
    shutdown: CancellationToken,
    clock: Instant,
) {
    let mut core = HubCore::new(Uuid::new_v4());
    let mut outputs = BTreeMap::<LinkId, Output>::new();
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    loop {
        let stopping;
        let events = tokio::select! {
            biased;
            _ = shutdown.cancelled() => { stopping = true; vec![Event::Shutdown] }
            _ = revoked.notified() => {
                stopping=false;
                outputs.values().filter(|out| *out.terminal.borrow()==Some(ErrorCode::Revoked)).map(|out| Event::Revoke {key:out.key}).collect()
            }
            input = rx.recv() => {
                stopping = false;
                match input {
                    Some(Input::Attach { link, key, hello, output }) => {
                        if *output.terminal.borrow()==Some(ErrorCode::Revoked) { security.lock().unwrap().remove(&link); continue; }
                        // A link consumes a core device slot. Reject excess sockets without retaining them.
                        if outputs.len() >= 64 && !outputs.values().any(|old| old.key == key) {
                            output.terminal.send_replace(Some(ErrorCode::Overflow));
                            security.lock().unwrap().remove(&link);
                            continue;
                        }
                        outputs.insert(link, output);
                        vec![Event::Connect { key, link, hello }]
                    }
                    Some(Input::Event(event)) => {
                        if let Event::Lost { link } = &event { outputs.remove(link); security.lock().unwrap().remove(link); }
                        vec![event]
                    },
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
                unix_ms: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64,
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
                        security.lock().unwrap().remove(&link);
                    }
                }
            }
        }
        if stopping {
            break;
        }
    }
}

#[cfg(test)]
mod registration_tests {
    use super::*;
    #[tokio::test]
    async fn pre_hello_observation_storage_is_bounded_and_released_by_its_owner()
     {
        let hub = RemoteHub::spawn();
        let key = DeviceKey {
            account_id: Uuid::new_v4(),
            client_device_id: Uuid::new_v4(),
        };
        let registrations: Vec<_> =
            (0..65).map(|_| hub.register(key)).collect();
        assert_eq!(hub.security.lock().unwrap().len(), 65);
        let excess = hub.register(key);
        assert_eq!(*excess.observed.borrow(), Some(ErrorCode::Overflow));
        assert_eq!(hub.security.lock().unwrap().len(), 65);
        drop(registrations);
        assert!(hub.security.lock().unwrap().is_empty());
        drop(excess);
        assert!(hub.security.lock().unwrap().is_empty());
        hub.shutdown();
    }
}
