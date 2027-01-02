use super::{
    StoryParty,
    party::{Access, Look, No},
    party_progress::PartyProgress,
    party_store::PartyStore,
};
use ferrex_core::database::repositories::{
    channels::PostgresChannelRepository, watch_parties::WatchParties,
};
use ferrex_remote_core::{
    Effect, Event, HubCore, LinkId, Now, hub::PartyCheck, wire::*,
};
use std::sync::{Arc, Mutex};
use std::{
    collections::{BTreeMap, VecDeque},
    net::IpAddr,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Notify, Semaphore, mpsc, oneshot, watch};
type NameSlot = Arc<Mutex<Option<Text>>>;
type StoryRead = (DeviceKey, oneshot::Sender<Option<StoryParty>>);
type SecurityLinks = Arc<
    Mutex<
        BTreeMap<
            LinkId,
            (DeviceKey, watch::Sender<Option<ErrorCode>>, NameSlot),
        >,
    >,
>;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct RemoteHub {
    boot: Uuid,
    tx: mpsc::Sender<Input>,
    stories: mpsc::Sender<StoryRead>,
    pub(crate) party_progress: PartyProgress,
    security: SecurityLinks,
    revoked: Arc<Notify>,
    cached_revocations: Arc<Mutex<BTreeMap<DeviceKey, bool>>>,
    shutdown: CancellationToken,
    /// The hub has stopped, and its parties are written down.
    stopped: CancellationToken,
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
        display_name: NameSlot,
        address: Option<IpAddr>,
        output: Output,
    },
    Event(Event),
    PartyAccess {
        link: LinkId,
        check: PartyCheck,
        decision: Look<Access>,
        failures: mpsc::WeakSender<Input>,
    },
}
/// Internal socket identity. Never print auth session IDs in actor traces.
#[derive(Clone, Copy)]
struct SocketLogin(Uuid);
impl std::fmt::Debug for SocketLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SocketLogin(..)")
    }
}
#[derive(Debug)]
struct Output {
    key: DeviceKey,
    login: SocketLogin,
    commands: mpsc::Sender<ServerFrame>,
    checks: mpsc::Sender<PartyCheck>,
    roster: watch::Sender<Option<Roster>>,
    terminal: watch::Sender<Option<ErrorCode>>,
}
/// Owns the auth observation from before final eligibility through socket close.
pub(super) struct Registration {
    pub link: LinkId,
    pub key: DeviceKey,
    login: SocketLogin,
    pub terminal: watch::Sender<Option<ErrorCode>>,
    pub observed: watch::Receiver<Option<ErrorCode>>,
    pub display_name: NameSlot,
    /// Where it comes from, which may be a proxy.
    pub address: Option<IpAddr>,
    security: SecurityLinks,
}
impl Registration {
    pub fn login(&self) -> Uuid {
        self.login.0
    }
}
impl Drop for Registration {
    fn drop(&mut self) {
        self.security.lock().unwrap().remove(&self.link);
    }
}
pub struct Incoming {
    pub commands: mpsc::Receiver<ServerFrame>,
    pub checks: mpsc::Receiver<PartyCheck>,
    pub roster: watch::Receiver<Option<Roster>>,
    pub terminal: watch::Receiver<Option<ErrorCode>>,
}
impl RemoteHub {
    #[cfg(test)]
    pub fn spawn() -> Self {
        Self::with_database(None)
    }
    /// Goes on with the parties of the server before this one, if it can
    /// read them.
    pub(crate) fn with_database(pool: Option<sqlx::PgPool>) -> Self {
        let channels = pool.clone().map(PostgresChannelRepository::new);
        let store = pool.map(|pool| PartyStore::new(WatchParties::new(pool)));
        let (tx, rx) = mpsc::channel(256);
        let (stories, reads) = mpsc::channel(32);
        let shutdown = CancellationToken::new();
        let stopped = CancellationToken::new();
        let clock = Instant::now();
        let security = SecurityLinks::default();
        let revoked = Arc::new(Notify::new());
        let cached_revocations = Arc::new(Mutex::new(BTreeMap::new()));
        let party_progress = PartyProgress::with_channels(channels);
        let boot = Uuid::new_v4();
        let hub = run(
            boot,
            (rx, reads),
            party_progress.clone(),
            store,
            security.clone(),
            revoked.clone(),
            cached_revocations.clone(),
            shutdown.clone(),
            clock,
        );
        let done = stopped.clone().drop_guard();
        tokio::spawn(async move {
            hub.await;
            drop(done);
        });
        Self {
            boot,
            tx,
            stories,
            party_progress,
            security,
            revoked,
            cached_revocations,
            shutdown,
            stopped,
            clock,
            serialization: Arc::new(Semaphore::new(64)),
            #[cfg(test)]
            attach_entered: None,
        }
    }
    #[cfg(test)]
    pub(super) fn congested_for_test() -> (Self, impl Send, Arc<Notify>) {
        let (tx, rx) = mpsc::channel(1);
        let (stories, reads) = mpsc::channel(1);
        stories
            .try_send((
                DeviceKey {
                    account_id: Uuid::new_v4(),
                    client_device_id: Uuid::new_v4(),
                },
                oneshot::channel().0,
            ))
            .unwrap();
        tx.try_send(Input::Event(Event::Tick)).unwrap();
        let entered = Arc::new(Notify::new());
        (
            Self {
                boot: Uuid::new_v4(),
                tx,
                stories,
                party_progress: PartyProgress::default(),
                security: SecurityLinks::default(),
                revoked: Arc::new(Notify::new()),
                cached_revocations: Arc::new(Mutex::new(BTreeMap::new())),
                shutdown: CancellationToken::new(),
                stopped: CancellationToken::new(),
                clock: Instant::now(),
                serialization: Arc::new(Semaphore::new(64)),
                attach_entered: Some(entered.clone()),
            },
            (rx, reads),
            entered,
        )
    }
    pub fn observe_revocations(
        &self,
        events: ferrex_core::domain::users::auth::domain::services::AuthRevocations,
    ) {
        let security = Arc::downgrade(&self.security);
        let revoked = Arc::downgrade(&self.revoked);
        let cached_revocations = Arc::downgrade(&self.cached_revocations);
        // A committed event synchronously marks each matching link's existing
        // terminal watch. Notify coalesces wakeups; the marks cannot be dropped
        // or overwritten by a saturated ordinary queue, and storage is link-bounded.
        events.observe(Arc::new(move |event| {
            let (Some(security), Some(revoked)) =
                (security.upgrade(), revoked.upgrade())
            else {
                return;
            };
            if let Some(cached) = cached_revocations.upgrade() {
                let key = DeviceKey {
                    account_id: event.account,
                    client_device_id: event.client,
                };
                if let Some(pending) = cached.lock().unwrap().get_mut(&key) {
                    *pending = true;
                }
            }
            for (key, terminal, _) in security.lock().unwrap().values() {
                if key.account_id == event.account
                    && key.client_device_id == event.client
                {
                    terminal.send_replace(Some(ErrorCode::Revoked));
                }
            }
            revoked.notify_one();
        }));
    }

    /// Names this run of the server. The next one has another name.
    pub fn boot(&self) -> Uuid {
        self.boot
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
    /// After this the next server finds every party.
    pub async fn stopped(&self) {
        self.stopped.cancelled().await
    }
    pub async fn event(&self, event: Event) -> bool {
        self.tx.send(Input::Event(event)).await.is_ok()
    }

    /// An optional recap must leave ordinary transport responsive. A busy
    /// actor or a closing socket simply means no usable snapshot.
    pub async fn story_party(&self, key: DeviceKey) -> Option<StoryParty> {
        let (reply, receive) = oneshot::channel();
        self.stories.try_send((key, reply)).ok()?;
        tokio::select! {
            biased;
            _ = self.shutdown.cancelled() => None,
            result = tokio::time::timeout(Duration::from_secs(1), receive) => {
                result.ok()?.ok()?
            }
        }
    }

    pub(super) async fn party_access(
        &self,
        link: LinkId,
        check: PartyCheck,
        decision: Look<Access>,
    ) -> bool {
        self.tx
            .send(Input::PartyAccess {
                link,
                check,
                decision,
                failures: self.tx.downgrade(),
            })
            .await
            .is_ok()
    }
    pub async fn rename(&self, key: DeviceKey, name: Text) -> bool {
        for (registered, _, slot) in self.security.lock().unwrap().values() {
            if *registered == key {
                *slot.lock().unwrap() = Some(name.clone());
            }
        }
        self.event(Event::Rename { key, name }).await
    }
    pub async fn revoke_account(&self, user: Uuid) {
        for (key, pending) in self.cached_revocations.lock().unwrap().iter_mut()
        {
            if key.account_id == user {
                *pending = true;
            }
        }
        for (key, terminal, _) in self.security.lock().unwrap().values() {
            if key.account_id == user {
                terminal.send_replace(Some(ErrorCode::Revoked));
            }
        }
        self.revoked.notify_one();
    }
    pub(super) fn register(&self, key: DeviceKey, login: Uuid) -> Registration {
        let link = LinkId(Uuid::new_v4());
        let (terminal, observed) = watch::channel(None);
        let display_name = NameSlot::default();
        let mut links = self.security.lock().unwrap();
        links.insert(link, (key, terminal.clone(), display_name.clone()));
        Registration {
            link,
            key,
            login: SocketLogin(login),
            terminal,
            observed,
            display_name,
            address: None,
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
        // Admission renewal, an interactive choice and an EOF transition
        // have independent deadlines on the same authenticated link.
        let (checks, checks_rx) = mpsc::channel(3);
        let (roster, roster_rx) = watch::channel(None);
        let terminal = registration.terminal.clone();
        let terminal_rx = registration.observed.clone();
        if terminal.borrow().is_some() {
            return Some(Incoming {
                commands: rx,
                checks: checks_rx,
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
                display_name: registration.display_name.clone(),
                address: registration.address,
                output: Output {
                    key,
                    login: registration.login,
                    commands,
                    checks,
                    roster,
                    terminal,
                },
            })
            .await
            .ok()?;
        Some(Incoming {
            commands: rx,
            checks: checks_rx,
            roster: roster_rx,
            terminal: terminal_rx,
        })
    }
}
fn story_snapshot(
    core: &HubCore,
    key: DeviceKey,
    now_us: u64,
    outputs: &BTreeMap<LinkId, Output>,
    security: &SecurityLinks,
    revoked: &Mutex<BTreeMap<DeviceKey, bool>>,
) -> Option<StoryParty> {
    let revoked = revoked.lock().unwrap();
    let registered = security.lock().unwrap();
    core.story_party(key, now_us, |member, link| {
        let out = outputs.get(&link)?;
        (revoked.get(&member) == Some(&false)
            && registered.get(&link).is_some_and(|(key, terminal, _)| {
                *key == member && terminal.borrow().is_none()
            })
            && out.key == member
            && out.terminal.borrow().is_none()
            && !out.commands.is_closed()
            && !out.checks.is_closed()
            && !out.roster.is_closed())
        .then_some(out.login.0)
    })
}

fn now(clock: Instant) -> Now {
    Now {
        us: clock.elapsed().as_micros() as u64,
        unix_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64,
    }
}

#[allow(clippy::too_many_arguments)]
async fn run(
    boot: Uuid,
    (mut rx, mut stories): (mpsc::Receiver<Input>, mpsc::Receiver<StoryRead>),
    party_progress: PartyProgress,
    store: Option<PartyStore>,
    security: SecurityLinks,
    revoked: Arc<Notify>,
    cached_revocations: Arc<Mutex<BTreeMap<DeviceKey, bool>>>,
    shutdown: CancellationToken,
    clock: Instant,
) {
    let mut core = HubCore::new(boot);
    let mut writer = None;
    if let Some(store) = &store {
        // Whoever connects meanwhile waits for its Welcome.
        let saved = tokio::select! {
            biased;
            _ = shutdown.cancelled() => return,
            saved = store.load() => saved,
        };
        if !saved.is_empty() {
            tracing::info!(
                parties = saved.len(),
                "watch parties wait for their screens after a restart"
            );
        }
        let at = now(clock);
        core.restore_parties(saved, at);
        store.keep(core.changed_parties(at), &mut core, at);
        party_progress.sync(&core, Instant::now(), None);
        party_progress.expect_all();
        writer = Some(tokio::spawn(store.clone().write()));
    }
    let mut membership = core.party_membership_revision();
    let mut last_sweep = Instant::now();
    let mut outputs = BTreeMap::<LinkId, Output>::new();
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    loop {
        let stopping;
        let mut opening = None;
        let mut adopted = None;
        let mut handoff = None;
        let events = tokio::select! {
            biased;
            _ = shutdown.cancelled() => { stopping = true; vec![Event::Shutdown] }
            _ = revoked.notified() => {
                stopping=false;
                let mut keys=outputs.values().filter(|out| *out.terminal.borrow()==Some(ErrorCode::Revoked)).map(|out|out.key).collect::<Vec<_>>();
                keys.extend(cached_revocations.lock().unwrap().iter().filter_map(|(key,pending)|pending.then_some(*key)));
                keys.sort_unstable();keys.dedup();keys.into_iter().map(|key|Event::Revoke{key}).collect()
            }
            input = rx.recv() => {
                stopping = false;
                match input {
                    Some(Input::Attach { link, key, hello, display_name, address, output }) => {
                        if *output.terminal.borrow()==Some(ErrorCode::Revoked) { security.lock().unwrap().remove(&link); continue; }
                        outputs.insert(link, output);
                        let mut events = vec![Event::Connect { key, link, hello }];
                        if let Some(name) = display_name.lock().unwrap().clone() { events.push(Event::Rename { key, name }); }
                        if let Some(address) = address { events.push(Event::Located { link, address }); }
                        events
                    }
                    Some(Input::PartyAccess { link, check, decision, failures }) => match decision {
                        Ok(access) => {
                            handoff=access.transfer.map(|pending|(pending,failures));
                            // An expired or superseded check cannot create its
                            // freshly allocated room, so its hint is discarded.
                            opening = access.existing.map(|(_, ids)| (access.grant.room, ids));
                            adopted = outputs.get(&link).map(|out| (out.key, access.existing, access.listening));
                            vec![Event::PartyAccess { link, check, grant: Some(access.grant) }]
                        }
                        Err(No::Refused) => vec![Event::PartyAccess { link, check, grant: None }],
                        Err(No::Failed) => vec![Event::PartyUnchecked { link, check }],
                    },
                    Some(Input::Event(event)) => {
                        if let Event::Lost { link } = &event { outputs.remove(link); security.lock().unwrap().remove(link); }
                        vec![event]
                    },
                    None => break,
                }
            }
            _ = tick.tick() => {
                stopping = false;
                if last_sweep.elapsed() >= Duration::from_secs(1) {
                    last_sweep = Instant::now();
                    party_progress.expire(last_sweep);
                }
                vec![Event::Tick]
            }
            // Reads have their own bounded queue. They cannot crowd out
            // transport, presence ticks or committed revocations.
            Some((key, reply)) = stories.recv() => {
                if !reply.is_closed() {
                    let now = clock.elapsed().as_micros() as u64;
                    let result = story_snapshot(
                        &core, key, now, &outputs, &security, &cached_revocations,
                    );
                    let _ = reply.send(result);
                }
                continue;
            }
        };
        let mut events = VecDeque::from(events);
        while let Some(event) = events.pop_front() {
            // Read time after waiting, so deadlines and Ping presence use receipt time.
            let now = now(clock);
            // The next server goes on from where every film is now.
            if stopping && let Some(store) = &store {
                store.keep(core.closing_parties(now), &mut core, now);
            }
            let effects = core.step(event, now);
            // A failed, expired or superseded invitation leaves its private
            // renderer untouched. Only the server's own fresh room can
            // consume the transfer. No database wait on the socket hub.
            if let Some((pending, failures)) = handoff.take() {
                let room = pending.room();
                if let Some((mark, snapshot)) =
                    core.opening_programme(room, now)
                    && pending.matches(
                        mark.owner,
                        mark.channel,
                        mark.session,
                        mark.entry,
                    )
                {
                    tokio::spawn(async move {
                        if !matches!(
                            tokio::time::timeout(
                                Duration::from_secs(5),
                                pending.commit(&snapshot)
                            )
                            .await,
                            Ok(Ok(()))
                        ) {
                            tracing::warn!(
                                "could not commit channel playback to the group"
                            );
                            if let Some(tx) = failures.upgrade() {
                                let _ = tx
                                    .send(Input::Event(
                                        Event::ProgrammeAborted { room },
                                    ))
                                    .await;
                            }
                        }
                    });
                }
            }
            if membership != core.party_membership_revision() {
                membership = core.party_membership_revision();
                party_progress.sync(&core, Instant::now(), opening.take());
            }
            if let Some((key, playing, listening)) = adopted.take() {
                if let Some((target, delivery)) = playing {
                    party_progress.adopt(key, target, delivery);
                }
                if let Some((play, lease)) = listening {
                    party_progress.adopt_lease(key, play, lease);
                }
            }
            // Every link goes down with the server. That changes no party.
            if !stopping {
                let changes = core.changed_parties(now);
                if let Some(store) = &store {
                    store.keep(changes, &mut core, now);
                }
            }
            // Only keys currently retained by the pure core are observed;
            // offline revocations coalesce without depending on socket presence.
            {
                let keys = core.device_keys();
                let mut cached = cached_revocations.lock().unwrap();
                cached.retain(|key, _| keys.contains(key));
                for key in keys {
                    cached.entry(key).or_insert(false);
                }
            }
            for effect in effects {
                match effect {
                    Effect::CheckParty { link, check } => {
                        if let Some(out) = outputs.get(&link)
                            && out.checks.try_send(check.clone()).is_err()
                        {
                            events.push_back(Event::PartyUnchecked {
                                link,
                                check,
                            });
                        }
                    }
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
    if let (Some(store), Some(writer)) = (store, writer) {
        store.finish().await;
        writer.abort();
    }
}

#[cfg(test)]
mod story_tests;

#[cfg(test)]
mod registration_tests {
    use super::*;
    #[tokio::test]
    async fn pre_hello_observation_accepts_more_than_sixty_four_and_releases_owners()
     {
        let hub = RemoteHub::spawn();
        let key = DeviceKey {
            account_id: Uuid::new_v4(),
            client_device_id: Uuid::new_v4(),
        };
        let registrations: Vec<_> =
            (0..80).map(|_| hub.register(key, Uuid::new_v4())).collect();
        assert_eq!(hub.security.lock().unwrap().len(), 80);
        assert!(registrations.iter().all(|r| r.observed.borrow().is_none()));
        drop(registrations);
        assert!(hub.security.lock().unwrap().is_empty());
        hub.shutdown();
    }
}

#[cfg(test)]
mod device_count_tests {
    use super::*;

    #[tokio::test]
    async fn eighty_attached_devices_receive_the_complete_account_roster() {
        let hub = RemoteHub::spawn();
        let account_id = Uuid::new_v4();
        let mut attached = Vec::new();
        for _ in 0..80 {
            let registration = hub.register(
                DeviceKey {
                    account_id,
                    client_device_id: Uuid::new_v4(),
                },
                Uuid::new_v4(),
            );
            let incoming = hub
                .attach(
                    &registration,
                    Hello {
                        protocol: PROTOCOL,
                        party_version: None,
                        run: Uuid::new_v4(),
                        roles: Limited::new(vec![LinkRole::Controller])
                            .unwrap(),
                        platform: Text::new("count-regression").unwrap(),
                        caps: Caps {
                            video: true,
                            audio: false,
                        },
                        state: DeviceState {
                            name: Text::new("device").unwrap(),
                            accepts_remote_start: true,
                            background: false,
                            volume_ppm: 1_000_000,
                            session: None,
                            last_intents: Limited::default(),
                        },
                    },
                )
                .await
                .unwrap();
            attached.push((registration, incoming));
        }
        let (_, last) = attached.last_mut().unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if last
                    .roster
                    .borrow_and_update()
                    .as_ref()
                    .is_some_and(|r| r.devices.len() == 80)
                {
                    break;
                }
                last.roster.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        assert!(
            attached
                .iter()
                .all(|(_, incoming)| incoming.terminal.borrow().is_none())
        );
        hub.shutdown();
    }
}
