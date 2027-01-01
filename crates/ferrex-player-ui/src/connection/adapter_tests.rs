//! The C1-C8 failure suite (user plan 2.5) on the desktop adapter: the real
//! HTTP stack (the API client, its 401 hook and the auth manager's
//! single-flight refresh), this host and the lifecycle, against a loopback
//! server that injects faults. The lifecycle's decisions are its fixtures';
//! these pin that the desktop runs them on its real clients. The physical
//! halves (C5's real suspend, C7's controller and D-pad) stay with the
//! device runs.
use super::*;
use crate::domains::{
    auth::{messages::AuthMessage, types::AuthenticationFlow},
    ui::{collection_save::CollectionSaveMessage, messages::UiMessage},
};
use ferrex_console::libraries::{Kind, LIBRARIES, Libraries, Library};
use ferrex_core::{
    api::routes::v1,
    player_prelude::{AuthToken, LibraryId, Role},
};
use ferrex_player_api::{
    ApiClient,
    adapters::ApiClientAdapter,
    content_access::CONTENT_ACCESS_PATH,
    services::api::ApiService,
    testing::http::{Http, Reply, Request},
};
use ferrex_player_auth::{
    adapter::AuthManagerAdapter, manager::AuthManager, storage::AuthStorage,
};
use ferrex_player_foundation::host_clock;
use ferrex_presentation::connection_lifecycle::OutageCause;
use futures::{StreamExt, stream::SelectAll};
use std::sync::{Arc, Mutex};

const SERVER_ID: uuid::Uuid = uuid::Uuid::from_u128(0xc0de_0001);

fn user() -> User {
    // A restored profile and its server readback have the same timestamps.
    let now = chrono::DateTime::UNIX_EPOCH;
    let mut user = User {
        id: uuid::Uuid::from_u128(0xc0de_0002),
        username: "viewer".into(),
        display_name: "Viewer".into(),
        avatar_url: None,
        created_at: now,
        updated_at: now,
        last_login: None,
        is_active: true,
        email: None,
        preferences: Default::default(),
    };
    user.preferences.auto_login_enabled = true;
    user
}

fn permissions() -> UserPermissions {
    UserPermissions {
        user_id: user().id,
        roles: Vec::new(),
        permissions: std::collections::HashMap::new(),
        permission_details: None,
    }
}

fn token(access: &str) -> AuthToken {
    AuthToken {
        access_token: access.into(),
        refresh_token: format!("refresh-{access}"),
        expires_in: 900,
        session_id: None,
        device_session_id: None,
        user_id: Some(user().id),
        scope: Default::default(),
    }
}

fn library(id: LibraryId) -> Library {
    Library {
        id: id.0,
        recordings: false,
        name: "Films".into(),
        kind: Kind::Films,
        on: true,
        watches: true,
        anime: None,
        lookup: None,
        music_lookup: None,
        regular: true,
        every_minutes: 60,
        folders: Vec::new(),
        titles: 0,
        episodes: 0,
        bytes: 0,
        problems: 0,
        doubtful: 0,
        scan: None,
        ended: Vec::new(),
        people: Vec::new(),
    }
}

/// What the loopback server answers and the faults it injects; tests change
/// it as they go.
#[derive(Default)]
struct Script {
    /// One server delay per independent HTTP request in the startup profile.
    response_delay: Duration,
    /// The server is down: every request goes unanswered.
    down: bool,
    /// The access token the server accepts; any other bearer gets 401.
    token: String,
    /// Refreshes answered, each issuing the next token.
    refreshes: usize,
    /// A refresh is refused with 401.
    refuse_refresh: bool,
    /// The setup status says that the server needs its first account.
    needs_setup: bool,
    hold_identity:
        Option<(Arc<tokio::sync::Notify>, std::sync::mpsc::Receiver<()>)>,
    /// The next refresh answer's body is held until the test releases it.
    hold_refresh:
        Option<(Arc<tokio::sync::Notify>, std::sync::mpsc::Receiver<()>)>,
    /// The libraries, all of which the account sees.
    libraries: Vec<LibraryId>,
    /// The next list of them for the console is held until the test releases
    /// it.
    hold_libraries:
        Option<(Arc<tokio::sync::Notify>, std::sync::mpsc::Receiver<()>)>,
    /// The answer to the next order about a scan is held in the same way.
    hold_scan:
        Option<(Arc<tokio::sync::Notify>, std::sync::mpsc::Receiver<()>)>,
    /// Verifications are refused with this status.
    refuse_access: Option<u16>,
    /// Verification answers are cut off mid-body.
    cut_access: bool,
    /// The server clock's offset from the client's, in ms.
    skew_ms: i64,
    /// Verifications are answered without the v2 lease.
    legacy: bool,
    /// Each request's method, path and bearer, and its arrival on the boot
    /// clock.
    arrivals: Vec<Arrival>,
}

impl Script {
    /// The server starts from nothing: it knows nobody any more.
    fn lose_the_accounts(&mut self) {
        self.token = "nobody".into();
        self.refuse_refresh = true;
        self.needs_setup = true;
    }
}

#[derive(Debug, Clone)]
struct Arrival {
    method: String,
    path: String,
    bearer: String,
    at_us: u64,
}

fn answer(script: &Mutex<Script>, request: &Request) -> Reply {
    let mut script = script.lock().unwrap();
    let path = request.target.split('?').next().unwrap_or("").to_owned();
    script.arrivals.push(Arrival {
        method: request.method.clone(),
        path: path.clone(),
        bearer: request.bearer.clone(),
        at_us: host_clock::suspend_inclusive_us(),
    });
    if script.down {
        return Reply::hang_up();
    }
    let bearer = format!("Bearer {}", script.token);
    match path.as_str() {
        v1::setup::STATUS => Reply::data(
            serde_json::json!({ "needs_setup": script.needs_setup }),
        ),
        v1::setup::CLAIM_START if !script.needs_setup => {
            Reply::error(410, "Setup has already been completed")
        }
        v1::auth::REFRESH if script.refuse_refresh => {
            Reply::error(401, "refresh refused")
        }
        v1::auth::REFRESH => {
            script.refreshes += 1;
            script.token = format!("access-{}", script.refreshes);
            let mut reply = Reply::data(token(&script.token));
            reply.body_gate = script.hold_refresh.take();
            reply
        }
        v1::auth::LOGOUT => Reply::raw(204, String::new()),
        _ if request.bearer != bearer => Reply::error(401, "expired"),
        v1::users::CURRENT => {
            let mut reply = Reply::data(user());
            reply.body_gate = script.hold_identity.take();
            reply
        }
        v1::roles::MY_PERMISSIONS => Reply::data(permissions()),
        LIBRARIES if request.method == "POST" => {
            script.libraries.push(LibraryId(uuid::Uuid::new_v4()));
            Reply::data(())
        }
        LIBRARIES => {
            let all = script.libraries.iter().copied().map(library).collect();
            let disks = Vec::new();
            let mut reply = Reply::data(Libraries {
                all,
                disks,
                presets: Vec::new(),
                anime_lookup: false,
                from_sources: false,
                music_lookup: false,
                music_progress: Vec::new(),
            });
            reply.body_gate = script.hold_libraries.take();
            reply
        }
        order if order.starts_with(LIBRARIES) => {
            let mut reply = Reply::data(());
            reply.body_gate = script.hold_scan.take();
            reply
        }
        CONTENT_ACCESS_PATH => {
            if let Some(status) = script.refuse_access {
                return Reply::error(status, "refused");
            }
            let now = chrono::Utc::now()
                + chrono::Duration::milliseconds(script.skew_ms);
            let snapshot = ContentAccessSnapshot {
                account_id: user().id,
                server_id: SERVER_ID,
                policy_revision: 1,
                corpus_revision: 1 + script.libraries.len() as i64,
                permitted_library_ids: script.libraries.clone(),
                verified_at: now,
                expires_at: now + chrono::Duration::hours(1),
            };
            let envelope =
                serde_json::json!({"status": "success", "data": snapshot});
            let body = if script.legacy {
                envelope
            } else {
                ferrex_player_api::testing::stubs::api::with_lease(
                    envelope,
                    &request.head,
                )
            };
            let mut reply = Reply::raw(200, body.to_string());
            reply.truncate = script.cut_access;
            reply
        }
        _ => Reply::error(404, "not found"),
    }
}

/// The desktop host on the loopback server: a State whose API service and
/// auth manager share one client, with a session stored for the server. It
/// runs every task the host returns, routes the messages they yield for the
/// connection and the console back through the update (fenced as the root
/// fences them), feeds the API client's signals and samples the clocks as the
/// ticker does.
struct Host {
    state: Box<State>,
    api: ApiClient,
    script: Arc<Mutex<Script>>,
    running: SelectAll<
        futures::stream::BoxStream<
            'static,
            iced_runtime::Action<DomainMessage>,
        >,
    >,
    signals: tokio::sync::broadcast::Receiver<ConnectionSignal>,
    /// Outputs that are neither the connection's nor the console's (the
    /// native consequences).
    others: Vec<DomainMessage>,
    _storage: tempfile::TempDir,
    _http: Http,
}

impl Host {
    async fn new(configure: impl FnOnce(&mut Script)) -> Self {
        let mut script = Script {
            token: "access-0".into(),
            ..Script::default()
        };
        configure(&mut script);
        let script = Arc::new(Mutex::new(script));
        let http = {
            let script = script.clone();
            Http::new(move |request| {
                let response = answer(&script, request);
                let delay = script.lock().unwrap().response_delay;
                if !delay.is_zero() {
                    std::thread::sleep(delay);
                }
                response
            })
        };
        let mut state = Box::new(State::new(http.url.clone()));
        let api = ApiClient::new(http.url.clone());
        let storage = tempfile::tempdir().unwrap();
        let manager = Arc::new(AuthManager::with_context(
            api.clone(),
            Arc::new(AuthStorage::with_cache_path(
                storage.path().join("auth.enc"),
            )),
            storage.path().join("device.json"),
        ));
        let service: Arc<dyn ApiService> =
            Arc::new(ApiClientAdapter::new(Arc::new(api.clone())));
        state.api_service = service.clone();
        state.domains.auth.state.api_service = service.clone();
        state.domains.auth.state.auth_service =
            Arc::new(AuthManagerAdapter::new(manager.clone()));
        // The session a previous run stored for this server.
        let user = user();
        let fingerprint =
            manager.device_auth_cache_fingerprint().await.unwrap();
        manager
            .auth_storage()
            .set_auto_login(&user.id, true)
            .await
            .unwrap();
        let now = chrono::Utc::now();
        let stored = StoredAuth {
            token: token("access-0"),
            permissions: Some(permissions()),
            user,
            server_url: state.server_url.clone(),
            stored_at: now,
            device_trust_expires_at: Some(now + chrono::Duration::days(10)),
            refresh_token: Some("refresh-access-0".into()),
        };
        manager
            .auth_storage()
            .save_auth(&stored, &fingerprint)
            .await
            .unwrap();
        let signals = service.connection_signals().unwrap();
        let mut host = Self {
            state,
            api,
            script,
            running: SelectAll::new(),
            signals,
            others: Vec::new(),
            _storage: storage,
            _http: http,
        };
        let started = start(&mut host.state);
        host.run(started);
        host
    }

    /// Start with the session restored: Ready.
    async fn ready(configure: impl FnOnce(&mut Script)) -> Self {
        let mut host = Self::new(configure).await;
        host.until("Ready", |state| {
            matches!(
                state.connection.state(),
                Some(ConnectionState::Ready { .. })
            )
        })
        .await;
        host
    }

    fn run(&mut self, task: Task<DomainMessage>) {
        let task = crate::endpoint::fence(task, self.state.connection.epoch());
        if let Some(stream) = iced_runtime::task::into_stream(task) {
            self.running.push(stream);
        }
    }

    /// Route a message as the root does.
    fn send(&mut self, message: DomainMessage) {
        let task = crate::update::update(&mut self.state, message);
        self.run(task);
    }

    fn output(&mut self, message: DomainMessage) {
        let epoch = self.state.connection.epoch();
        let Some(message) = crate::endpoint::admit(message, epoch) else {
            return;
        };
        match message {
            DomainMessage::Connection(_) | DomainMessage::Console(_) => {
                self.send(message)
            }
            _ => self.others.push(message),
        }
    }

    /// Step the lifecycle with a host event and run its effects.
    fn event(&mut self, event: ConnectionEvent) {
        let result = step(&mut self.state, event);
        let task = settle(&mut self.state, result);
        self.run(task);
    }

    /// One ticker sample: both clocks, read together.
    fn tick(&mut self) {
        self.send(message(Message::Clock {
            boot_us: host_clock::suspend_inclusive_us(),
            mono_us: host_clock::monotonic_us(),
        }));
    }

    /// Run one output, signal or ticker sample (the ticker after 50 ms
    /// idle).
    async fn turn(&mut self) {
        tokio::select! {
            Some(action) = self.running.next() => {
                if let iced_runtime::Action::Output(message) = action {
                    self.output(message);
                }
            }
            Ok(signal) = self.signals.recv() => {
                self.send(message(Message::Signal(signal)));
            }
            () = tokio::time::sleep(Duration::from_millis(50)) => self.tick(),
        }
    }

    /// Run tasks, signals and the ticker until `done` holds (10 s at most).
    async fn until(&mut self, what: &str, done: impl Fn(&State) -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !done(&self.state) {
            assert!(
                std::time::Instant::now() < deadline,
                "{what}: still {:?}",
                self.state.connection.state()
            );
            self.turn().await;
        }
    }

    /// Run as [`Self::until`] does, with the login flow's own messages,
    /// until that flow is where `done` wants it.
    async fn until_flow(
        &mut self,
        what: &str,
        done: impl Fn(&AuthenticationFlow) -> bool,
    ) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !done(&self.state.domains.auth.state.auth_flow) {
            assert!(
                std::time::Instant::now() < deadline,
                "{what}: still {:?}",
                self.state.domains.auth.state.auth_flow
            );
            self.turn().await;
            for message in std::mem::take(&mut self.others) {
                if matches!(message, DomainMessage::Auth(_)) {
                    self.send(message);
                }
            }
        }
    }

    /// Run tasks, signals and the ticker for `period`.
    async fn pump(&mut self, period: Duration) {
        let end = std::time::Instant::now() + period;
        while std::time::Instant::now() < end {
            self.turn().await;
        }
    }

    fn script(&self) -> std::sync::MutexGuard<'_, Script> {
        self.script.lock().unwrap()
    }

    /// The requests that arrived for `path` since `from` (an index into
    /// the arrivals).
    fn arrived(&self, path: &str, from: usize) -> Vec<Arrival> {
        self.script().arrivals[from..]
            .iter()
            .filter(|arrival| arrival.path == path)
            .cloned()
            .collect()
    }

    fn arrivals(&self) -> usize {
        self.script().arrivals.len()
    }

    /// A request outside the lifecycle, run on the API client: answered?
    fn outside(&self) -> tokio::task::JoinHandle<bool> {
        let api = self.api.clone();
        tokio::spawn(async move {
            api.get::<serde_json::Value>(v1::users::CURRENT)
                .await
                .is_ok()
        })
    }
}

fn ready(state: &State) -> bool {
    matches!(
        state.connection.state(),
        Some(ConnectionState::Ready { .. })
    )
}

fn retry_at(state: &State) -> Option<u64> {
    match state.connection.state() {
        Some(ConnectionState::Unavailable {
            next_retry_at_us, ..
        }) => *next_retry_at_us,
        _ => None,
    }
}

#[tokio::test]
async fn restore_overlaps_profile_reads_and_waits_for_both_before_access() {
    let (release, held) = std::sync::mpsc::channel();
    let mut host =
        Host::new(move |s| s.hold_identity = Some((Default::default(), held)))
            .await;
    assert_eq!(
        host.state.connection.connecting_step,
        Some(ConnectingStep::StoredSession)
    );
    host.until("probe", |state| {
        state.connection.connecting_step == Some(ConnectingStep::Server)
    })
    .await;
    host.until("identity", |state| {
        state.connection.connecting_step == Some(ConnectingStep::Account)
    })
    .await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while host.arrived(v1::roles::MY_PERMISSIONS, 0).is_empty()
            || host.arrived(v1::users::CURRENT, 0).is_empty()
        {
            host.turn().await;
        }
    })
    .await
    .expect("both requests start while the account reply is held");
    assert!(host.arrived(CONTENT_ACCESS_PATH, 0).is_empty());
    assert!(!host.state.connection.network_actions());
    release.send(()).unwrap();
    host.until("access", |state| {
        state.connection.connecting_step == Some(ConnectingStep::Access)
    })
    .await;
    host.until("ready", ready).await;
    assert_eq!(host.state.connection.connecting_step, None);
    assert_eq!(host.arrived(CONTENT_ACCESS_PATH, 0).len(), 1);
}

/// Excludes creating the fixture, including its first encrypted write. Time
/// from the very first poll of the desktop host through its Ready transition.
/// Keep production dependencies optimized when timing the storage path.
#[tokio::test]
#[ignore = "explicit saved-session and network delay profile"]
async fn first_display_profile_connection() {
    for delay_ms in [0, 60] {
        for run in 0..5 {
            let mut host = Host::new(|script| {
                script.response_delay = Duration::from_millis(delay_ms);
            })
            .await;
            let start = host_clock::suspend_inclusive_us();
            host.until("Ready", ready).await;
            let elapsed = host_clock::suspend_inclusive_us() - start;
            let at = |path| (host.arrived(path, 0)[0].at_us - start) / 1000;
            println!(
                "FIRST_DISPLAY connect delay_ms={delay_ms} run={run} probe_at_ms={} user_at_ms={} permissions_at_ms={} verify_at_ms={} ready_ms={}",
                at(v1::setup::STATUS),
                at(v1::users::CURRENT),
                at(v1::roles::MY_PERMISSIONS),
                at(CONTENT_ACCESS_PATH),
                elapsed / 1000,
            );
        }
    }
}

/// C1: a verification whose answer is cut off mid-body is an unanswered
/// request: the cached session stays browsable, the retry waits a jittered
/// 0.5-1 s, and recovery reads; nothing is written.
#[tokio::test]
async fn c1_a_dropped_answer_retries_after_a_jittered_delay_and_writes_nothing()
{
    let mut host = Host::ready(|_| {}).await;
    let authority = host.state.connection.authority().cloned().unwrap();
    host.script().cut_access = true;
    let from = host.arrivals();
    host.event(ConnectionEvent::Resumed { slept_us: 1 });
    host.until("the outage", |state| retry_at(state).is_some())
        .await;
    let seen = crate::host_now().mono_us;
    let retry = retry_at(&host.state).unwrap();
    assert!(matches!(
        host.state.connection.state(),
        Some(ConnectionState::Unavailable {
            cause: OutageCause::Unreachable,
            authority: Some(_),
            cached: true,
            ..
        })
    ));
    assert!(retry > seen + 400_000 && retry <= seen + 1_000_000);
    host.script().cut_access = false;
    let failed = host.arrivals();
    host.until("Ready again", ready).await;
    // The server was probed again only once the jittered retry came due.
    let probe = host.arrived(v1::setup::STATUS, failed)[0].at_us;
    assert!(probe >= retry, "probed {}us early", retry - probe);
    // The same session, read back: nothing was written.
    assert_eq!(host.state.connection.authority(), Some(&authority));
    let arrivals = host.script().arrivals[from..].to_vec();
    assert!(
        arrivals.iter().all(|arrival| arrival.method == "GET"),
        "{arrivals:?}"
    );
}

/// C2: two requests outside the lifecycle get 401 at once. The 401 hook's
/// single-flight refreshes once, both replay with the new token, and the
/// lifecycle's own refresh for the reported 401 joins it.
#[tokio::test]
async fn c2_two_401s_share_one_refresh_and_both_replay_with_the_new_token() {
    let mut host = Host::ready(|_| {}).await;
    let epoch = host.state.connection.epoch();
    // The server rotates the session: the stored token is refused.
    host.script().token = "rotated".into();
    let from = host.arrivals();
    let (a, b) = (host.outside(), host.outside());
    // The hook refreshes and both replay before the host hears of the 401
    // (the late order: the report waits in the signal channel). The
    // lifecycle's refresh for it then joins the one already done.
    while !(a.is_finished() && b.is_finished()) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    host.pump(Duration::from_millis(500)).await;
    assert!(a.await.unwrap() && b.await.unwrap());
    assert_eq!(host.script().refreshes, 1, "one refresh");
    let replays = host.arrived(v1::users::CURRENT, from);
    assert_eq!(
        replays
            .iter()
            .filter(|arrival| arrival.bearer == "Bearer access-1")
            .count(),
        2,
        "both replay with the new token: {replays:?}"
    );
    assert!(ready(&host.state));
    assert_eq!(host.state.connection.epoch(), epoch);
}

/// C3: a refresh still in flight when the user signs out: its late result
/// is dropped, and the token it brought is not kept.
#[tokio::test]
async fn c3_a_refresh_that_outlives_a_sign_out_is_dropped() {
    let mut host = Host::ready(|_| {}).await;
    let (started, release) = (
        Arc::new(tokio::sync::Notify::new()),
        std::sync::mpsc::channel(),
    );
    {
        let mut script = host.script();
        // The session's token is refused, and the refresh's answer is held.
        script.token = "rotated".into();
        script.hold_refresh = Some((started.clone(), release.1));
    }
    host.event(ConnectionEvent::Resumed { slept_us: 1 });
    let refreshing = started.notified();
    tokio::pin!(refreshing);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        tokio::select! {
            () = &mut refreshing => break,
            Some(iced_runtime::Action::Output(message)) = host.running.next() => {
                host.output(message);
            }
            () = tokio::time::sleep(Duration::from_millis(50)) => {
                assert!(std::time::Instant::now() < deadline, "no refresh");
            }
        }
    }
    let epoch = host.state.connection.epoch();
    host.send(DomainMessage::Auth(AuthMessage::Logout));
    assert!(host.state.connection.epoch() > epoch);
    let signed_out = host.state.connection.epoch();
    release.0.send(()).unwrap();
    // The held refresh answers, and the sign-out finishes.
    host.pump(Duration::from_millis(500)).await;
    assert!(matches!(
        host.state.connection.state(),
        Some(ConnectionState::SignedOut {
            reason: SignedOutReason::SignedOut,
            ..
        })
    ));
    assert_eq!(host.state.connection.epoch(), signed_out);
    assert!(host.state.connection.authority().is_none());
    assert!(
        host.api.get_token().await.is_none(),
        "the late token is not kept"
    );
}

/// C4: the server restarts. A request outside the lifecycle gets no answer,
/// probes fail and back off, then succeed: Ready with the same session, and
/// collection save is told to check its unresolved writes (`Resumed`, a
/// read), never bound again.
#[tokio::test]
async fn c4_a_restarted_server_backs_off_then_restores_the_same_session() {
    use crate::domains::ui::collection_save::sync_account;
    let mut host = Host::ready(|_| {}).await;
    let authority = host.state.connection.authority().cloned().unwrap();
    // Collection save's binding, as its next update would see it.
    drop(sync_account(&mut host.state));
    let bound = host.state.domains.ui.state.collection_save.bound().cloned();
    assert!(bound.is_some());
    host.script().down = true;
    let lost = host.outside();
    host.until("the outage", |state| retry_at(state).is_some())
        .await;
    assert!(!lost.await.unwrap());
    let first = retry_at(&host.state).unwrap();
    // The first retry fails too: the backoff grows.
    host.until("the second outage", |state| {
        retry_at(state).is_some_and(|at| at > first)
    })
    .await;
    host.script().down = false;
    host.others.clear();
    host.until("Ready again", ready).await;
    host.pump(Duration::from_millis(200)).await;
    assert_eq!(host.state.connection.authority(), Some(&authority));
    assert!(host.others.iter().any(|message| matches!(
        message,
        DomainMessage::Ui(UiMessage::CollectionSave(
            CollectionSaveMessage::Resumed
        ))
    )));
    // No Bind: Save's next update finds the binding it had.
    drop(sync_account(&mut host.state));
    assert_eq!(
        host.state.domains.ui.state.collection_save.bound().cloned(),
        bound
    );
}

/// C5: a wake from suspend, by the boot clock: the grant lapsed while the
/// monotonic clock stood still, so content is hidden and access is checked
/// again at once, not after a retry delay; the same session returns.
#[tokio::test]
async fn c5_a_wake_from_suspend_rechecks_at_once_on_the_suspend_inclusive_clock()
 {
    let mut host = Host::ready(|_| {}).await;
    let authority = host.state.connection.authority().cloned().unwrap();
    host.tick();
    let from = host.arrivals();
    // Two hours asleep: the boot clock counted them, the monotonic did not.
    let slept = 2 * 3_600 * 1_000_000;
    let boot = host_clock::suspend_inclusive_us();
    host.send(message(Message::Clock {
        boot_us: boot + slept,
        mono_us: host_clock::monotonic_us(),
    }));
    assert!(host.state.content_access.is_none());
    assert!(matches!(
        host.state.connection.state(),
        Some(ConnectionState::Unavailable {
            cause: OutageCause::AccessLapsed,
            cached: false,
            ..
        })
    ));
    host.until("Ready again", ready).await;
    let checks = host.arrived(CONTENT_ACCESS_PATH, from);
    assert!(
        checks
            .first()
            .is_some_and(|check| check.at_us < boot + 400_000),
        "the recheck waited: {checks:?}"
    );
    assert_eq!(host.state.connection.authority(), Some(&authority));
}

/// C6: with the v2 lease the client's wall clock never decides access:
/// 2 s ahead and 5 min either way are Ready. Only a lease-less (legacy)
/// answer is judged on the wall clock, and 5 min behind shows ClockMismatch.
#[tokio::test]
async fn c6_the_lease_ignores_clock_skew_and_a_legacy_answer_shows_clock_mismatch()
 {
    for skew_ms in [-2_000, 300_000, -300_000] {
        let host = Host::ready(|script| script.skew_ms = skew_ms).await;
        assert!(
            host.state.content_access.is_some(),
            "server {skew_ms} ms off"
        );
    }
    let mut host = Host::new(|script| {
        script.legacy = true;
        script.skew_ms = 300_000;
    })
    .await;
    host.until("ClockMismatch", |state| {
        matches!(
            state.connection.state(),
            Some(ConnectionState::ClockMismatch { .. })
        )
    })
    .await;
    assert!(host.state.content_access.is_none());
    assert!(crate::domains::ui::views::auth::access_error_shown(
        &host.state
    ));
}

/// C7: an unreachable server, an expired login and refused access reach
/// three distinct desktop screens, each with its own actions (Quit always,
/// as the desktop can quit). Their controller and D-pad reach is physical.
#[tokio::test]
async fn c7_unreachable_expired_and_refused_reach_distinct_screens() {
    use ConnectionActionKind as K;
    let kinds = |host: &Host| {
        host.state
            .connection
            .actions()
            .iter()
            .filter(|action| action.availability == Availability::Enabled)
            .map(|action| action.kind)
            .collect::<Vec<_>>()
    };
    // The server does not answer: the recovery card. The stored session
    // can still be signed out.
    let mut host = Host::new(|script| script.down = true).await;
    host.until("Unavailable", |state| retry_at(state).is_some())
        .await;
    assert!(crate::domains::ui::views::auth::recovery_shown(&host.state));
    assert_eq!(
        kinds(&host),
        [K::Retry, K::SignOut, K::ChangeServer, K::Quit]
    );

    // The stored login is refused and cannot be refreshed: the sign-in
    // form, saying why.
    let mut host = Host::new(|script| {
        script.token = "another".into();
        script.refuse_refresh = true;
    })
    .await;
    host.until("LoginExpired", |state| {
        matches!(
            state.connection.state(),
            Some(ConnectionState::LoginExpired { .. })
        )
    })
    .await;
    assert!(matches!(
        &host.state.domains.auth.state.auth_flow,
        // It was remembered, and nobody has chosen otherwise.
        AuthenticationFlow::PreAuthLogin {
            error: Some(error),
            remember_device: true,
            ..
        } if error.contains("session has ended")
    ));
    assert!(!crate::domains::ui::views::auth::recovery_shown(
        &host.state
    ));
    // Nothing to retry and no session to sign out of.
    assert_eq!(kinds(&host), [K::ChangeServer, K::Quit]);

    // Access is refused: the access-error screen.
    let mut host = Host::new(|script| script.refuse_access = Some(403)).await;
    host.until("AccessRejected", |state| {
        matches!(
            state.connection.state(),
            Some(ConnectionState::AccessRejected { .. })
        )
    })
    .await;
    assert!(crate::domains::ui::views::auth::access_error_shown(
        &host.state
    ));
    assert_eq!(
        kinds(&host),
        [K::Retry, K::SignOut, K::ChangeServer, K::Quit]
    );
}

/// Over a direct link, new services take over once an expired login is
/// cleared. Their sign-in form says the same as the one before.
#[tokio::test]
async fn an_expired_login_over_a_direct_link_is_explained_after_it_too() {
    let link = ferrex_model::connection::ConnectionDescriptor {
        version: 1,
        server_id: SERVER_ID,
        endpoint_key: "11".repeat(32),
        addresses: vec!["127.0.0.1:9".into()],
        directory_url: None,
        relay_url: None,
    };
    let direct = State::new(link.to_link().unwrap());
    let mut host = Host::new(|script| {
        script.token = "another".into();
        script.refuse_refresh = true;
    })
    .await;
    host.state.direct_connection = direct.direct_connection.clone();
    assert!(host.state.direct_connection.is_some());
    host.until("LoginExpired", |state| {
        matches!(
            state.connection.state(),
            Some(ConnectionState::LoginExpired { .. })
        )
    })
    .await;
    let notice = host.state.connection.notice.as_ref().unwrap();
    assert!(notice.password_form && notice.remember_device);
    let message = notice.message.as_ref().unwrap();
    assert!(message.contains("session has ended"));
}

/// Each server has a saved login of its own. By the time the lifecycle ends
/// the session at the last one, the services are those of the chosen one.
#[tokio::test]
async fn choosing_another_server_keeps_the_login_saved_for_it() {
    let mut host = Host::ready(|_| {}).await;
    let (opened, picker) = open_picker(&mut host.state);
    assert!(opened);
    let picker = settle(&mut host.state, picker);
    host.run(picker);
    host.state.server_url = "http://127.0.0.1:9".into();
    let chosen = server_chosen(&mut host.state);
    let chosen = settle(&mut host.state, chosen);
    host.run(chosen);
    host.until("the chosen server", |state| {
        matches!(
            state.connection.state(),
            Some(ConnectionState::SignedOut {
                reason: SignedOutReason::ChangedServer,
                ..
            })
        )
    })
    .await;
    // Time for what else follows from the choice.
    host.pump(Duration::from_millis(300)).await;
    let auth = host.state.domains.auth.state.auth_service.clone();
    assert!(auth.load_from_keychain().await.unwrap().is_some());
}

/// A server without any account refuses everybody. Whatever ended the
/// session, the setup follows, as it does at the next start, and not a form
/// for a password that nobody has.
#[tokio::test]
async fn a_server_that_lost_its_accounts_leads_to_the_setup() {
    let setup = |flow: &AuthenticationFlow| {
        matches!(flow, AuthenticationFlow::FirstRunSetup { .. })
    };
    // Its token is refused while somebody uses the app.
    let mut host = Host::ready(|_| {}).await;
    host.script().lose_the_accounts();
    drop(host.outside());
    host.until_flow("a refused session", setup).await;

    // Somebody signs out of it.
    let mut host = Host::ready(|_| {}).await;
    host.script().lose_the_accounts();
    host.send(DomainMessage::Auth(AuthMessage::Logout));
    host.until_flow("signing out", setup).await;

    // It happens while the form for the password is open.
    let mut host = Host::ready(|_| {}).await;
    host.send(DomainMessage::Auth(AuthMessage::Logout));
    host.until_flow("signed out", |flow| {
        matches!(flow, AuthenticationFlow::PreAuthLogin { .. })
    })
    .await;
    // What signing out asked is answered by then.
    host.pump(Duration::from_millis(200)).await;
    host.script().lose_the_accounts();
    host.send(DomainMessage::Auth(AuthMessage::AuthResult(Err(
        "Wrong user name or password.".into(),
    ))));
    host.until_flow("a refused password", setup).await;

    // Whoever is signed in has an account, although the status was read
    // before the first one was made.
    let host = Host::ready(|script| script.needs_setup = true).await;
    let status = host.state.connection.setup_status();
    assert!(status.is_some_and(|status| !status.needs_setup));
}

/// The other way round: the setup is open here while somebody finishes it
/// elsewhere, such as in a browser. Whichever step the server then refuses,
/// the form for signing in follows and says why.
#[tokio::test]
async fn a_setup_that_was_finished_elsewhere_leads_to_the_sign_in() {
    let wrong = || {
        let result = Err("Wrong user name or password.".into());
        DomainMessage::Auth(AuthMessage::AuthResult(result))
    };
    let setup = |flow: &AuthenticationFlow| {
        matches!(flow, AuthenticationFlow::FirstRunSetup { .. })
    };
    let mut host = Host::ready(|_| {}).await;
    host.send(DomainMessage::Auth(AuthMessage::Logout));
    host.until_flow("signed out", |flow| {
        matches!(flow, AuthenticationFlow::PreAuthLogin { .. })
    })
    .await;
    host.pump(Duration::from_millis(200)).await;
    let refused = Err("Setup has already been completed".into());
    for step in [
        AuthMessage::StartSetupClaim,
        AuthMessage::ClaimConfirmed(refused),
        AuthMessage::SetupError("Admin user already exists.".into()),
    ] {
        host.script().lose_the_accounts();
        host.send(wrong());
        host.until_flow("no account", setup).await;
        host.script().needs_setup = false;
        host.send(DomainMessage::Auth(step));
        host.until_flow("an account made elsewhere", |flow| {
            matches!(
                flow,
                AuthenticationFlow::PreAuthLogin { error: Some(words), .. }
                    if words.contains("already has an account")
            )
        })
        .await;
    }

    // A step that is refused for another reason leaves the setup open.
    host.script().needs_setup = true;
    host.send(wrong());
    host.until_flow("no account", setup).await;
    let code = AuthMessage::SetupError("This is not the setup code".into());
    host.send(DomainMessage::Auth(code));
    host.pump(Duration::from_millis(200)).await;
    assert!(matches!(
        &host.state.domains.auth.state.auth_flow,
        AuthenticationFlow::FirstRunSetup { error: Some(words), .. }
            if words.contains("setup code")
    ));
}

/// The remote of a television cannot take any step of the setup, so no
/// refusal tells that somebody finished it elsewhere. The app asks from time
/// to time while the setup is open, but not while the setup waits for an
/// answer: the account can be the one that it just made.
#[tokio::test]
async fn a_setup_that_waits_hears_of_an_account_that_was_made_elsewhere() {
    let asks = |host: &Host| {
        let asked = setup_elsewhere(&host.state);
        iced::advanced::subscription::into_recipes(asked).len()
    };
    let sends = |host: &mut Host, sent: bool| {
        let AuthenticationFlow::FirstRunSetup { loading, .. } =
            &mut host.state.domains.auth.state.auth_flow
        else {
            panic!("the setup is open");
        };
        *loading = sent;
    };
    let mut host = Host::ready(|_| {}).await;
    assert_eq!(asks(&host), 0, "somebody is signed in");
    host.script().lose_the_accounts();
    host.send(DomainMessage::Auth(AuthMessage::Logout));
    host.until_flow("no account", |flow| {
        matches!(flow, AuthenticationFlow::FirstRunSetup { .. })
    })
    .await;
    assert_eq!(asks(&host), 1);
    let asked = first_account(
        host.state.api_service.clone(),
        Duration::from_millis(20),
    );
    host.running
        .push(asked.map(iced_runtime::Action::Output).boxed());

    // As long as there is none, the setup stays open.
    host.pump(Duration::from_millis(200)).await;
    assert_eq!(asks(&host), 1);

    // The setup's own request made the account and is not answered yet.
    sends(&mut host, true);
    assert_eq!(asks(&host), 0);
    host.script().needs_setup = false;
    host.pump(Duration::from_millis(200)).await;
    sends(&mut host, false);
    host.until_flow("an account made elsewhere", |flow| {
        matches!(
            flow,
            AuthenticationFlow::PreAuthLogin { error: Some(words), .. }
                if words.contains("already has an account")
        )
    })
    .await;
    assert_eq!(asks(&host), 0, "there is something to sign in to");
}

/// Whoever adds a library sees one more, so the session gets a new epoch
/// while the console waits for answers. They are right all the same: the new
/// list is there at once, and no button stays busy.
#[tokio::test]
async fn the_console_hears_every_answer_when_a_library_is_added() {
    use crate::domains::console::Message as Console;
    use ferrex_console::{
        desk::Message as Desk,
        libraries::{Edit, Order},
        page::Page,
    };
    let desk = |message| {
        let message = ferrex_player_console::Message::Desk(message);
        DomainMessage::Console(Console::Window(message))
    };
    let films = LibraryId(uuid::Uuid::from_u128(1));
    // How many libraries it lists, and whether the order is still under way.
    let shown = move |state: &State| {
        let window = state.domains.console.window.as_ref().unwrap();
        let listed = window.console.libraries.as_ref();
        let listed = listed.map_or(0, |known| known.all.len());
        (listed, window.console.is_busy(&format!("scan {}", films.0)))
    };
    let mut host = Host::ready(|script| script.libraries = vec![films]).await;
    let administrator = Role {
        id: uuid::Uuid::from_u128(2),
        name: "admin".into(),
        description: None,
        is_system: true,
        created_at: 0,
    };
    host.state.domains.auth.state.user_permissions = Some(UserPermissions {
        roles: vec![administrator],
        ..permissions()
    });
    let open = Console::Open(Some(Page::Libraries));
    host.send(DomainMessage::Console(open));
    host.until("the list", |state| shown(state) == (1, false))
        .await;

    let (list, held_list) = std::sync::mpsc::channel();
    let (scan, held_scan) = std::sync::mpsc::channel();
    host.script().hold_libraries = Some((Default::default(), held_list));
    host.script().hold_scan = Some((Default::default(), held_scan));
    let epoch = host.state.connection.epoch();
    host.send(desk(Desk::Scan(films.0, Order::Start)));
    host.send(desk(Desk::WriteLibrary(None)));
    host.send(desk(Desk::EditLibrary(Edit::Take("/srv/more".into()))));
    host.send(desk(Desk::SaveLibrary));
    host.until("the new access", |state| {
        state.connection.epoch() > epoch && ready(state)
    })
    .await;
    assert_eq!(shown(&host.state), (1, true));
    list.send(()).unwrap();
    scan.send(()).unwrap();
    host.until("both answers", |state| shown(state) == (2, false))
        .await;
}

/// C8: the network returns during the backoff (the network monitor
/// portal's message): the server is probed at once, before the retry comes
/// due, and the backoff starts over.
#[tokio::test]
async fn c8_the_network_returning_during_backoff_probes_at_once_and_resets_it()
{
    let mut host = Host::ready(|_| {}).await;
    host.script().down = true;
    drop(host.outside());
    host.until("the outage", |state| retry_at(state).is_some())
        .await;
    let first = retry_at(&host.state).unwrap();
    host.until("the second outage", |state| {
        retry_at(state).is_some_and(|at| at > first)
    })
    .await;
    let second = retry_at(&host.state).unwrap();
    // Still down: the immediate probe fails, and the next delay is drawn
    // from the first step again (at most 1 s).
    let from = host.arrivals();
    host.send(message(Message::NetworkAvailable));
    host.until("probed", |state| {
        retry_at(state).is_some_and(|at| at != second)
    })
    .await;
    let now = crate::host_now().mono_us;
    let probes = host.arrived(v1::setup::STATUS, from);
    assert!(probes.first().is_some_and(|probe| probe.at_us < second));
    assert!(retry_at(&host.state).unwrap() <= now + 1_000_000);
    host.script().down = false;
    host.until("Ready again", ready).await;
}
