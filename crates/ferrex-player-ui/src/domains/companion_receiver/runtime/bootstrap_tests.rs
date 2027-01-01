//! Production attach/tick/update with fresh HTTP enrollment, a real empty mpv
//! worker and an actual predecessor process exit. No snapshot is pre-seeded.
use super::super::enrollment::tests::{api, presence, read};
use super::*;
use ferrex_core::domain::companion::connected::ReceiverSnapshotRules;
use ferrex_player_api::adapters::api_client_adapter::ApiClientAdapter;
use ferrex_player_playback::contract::{BackendRequest, PlaybackTarget};
use futures::StreamExt;
use serde_json::json;
use std::{
    collections::HashMap,
    io::{Read, Write},
    net::TcpListener,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    thread,
};

#[derive(Default)]
struct WireFacts {
    snapshots: HashMap<Uuid, ReceiverSnapshot>,
    requests: Vec<String>,
    closed: bool,
    first_closure_bytes: Option<Vec<u8>>,
}
struct HttpFixture {
    url: String,
    incarnation: Arc<AtomicU64>,
    facts: Arc<Mutex<WireFacts>>,
    stop: Arc<AtomicBool>,
    reject_publication_once: Arc<AtomicBool>,
    reject_registration_once: Arc<AtomicBool>,
    reject_closure_once: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}
impl HttpFixture {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let incarnation = Arc::new(AtomicU64::new(6));
        let facts = Arc::new(Mutex::new(WireFacts::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let reject_publication_once = Arc::new(AtomicBool::new(false));
        let reject_registration_once = Arc::new(AtomicBool::new(false));
        let fail_registration = reject_registration_once.clone();
        let reject_closure_once = Arc::new(AtomicBool::new(false));
        let fail_publication = reject_publication_once.clone();
        let fail_closure = reject_closure_once.clone();
        let (phase, observed, stopping) =
            (incarnation.clone(), facts.clone(), stop.clone());
        let join = thread::spawn(move || {
            while !stopping.load(Ordering::SeqCst) {
                let (mut socket, _) = match listener.accept() {
                    Ok(socket) => socket,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                    Err(e) => panic!("fixture accept: {e}"),
                };
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut bytes = vec![];
                let (end, length) = loop {
                    let mut buffer = [0; 4096];
                    let count = socket.read(&mut buffer).unwrap();
                    assert_ne!(count, 0);
                    bytes.extend_from_slice(&buffer[..count]);
                    if let Some(end) =
                        bytes.windows(4).position(|b| b == b"\r\n\r\n")
                    {
                        let head = String::from_utf8_lossy(&bytes[..end]);
                        let length = head
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length: ")
                                    .and_then(|n| n.parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + length {
                            break (end, length);
                        }
                    }
                };
                let head = String::from_utf8_lossy(&bytes[..end]);
                let first = head.lines().next().unwrap();
                let mut fields = first.split_whitespace();
                let method = fields.next().unwrap();
                let path = fields.next().unwrap();
                let body = &bytes[end + 4..end + 4 + length];
                let current =
                    Uuid::from_u128(phase.load(Ordering::SeqCst) as u128);
                let mut p = presence();
                p["incarnation"] = json!(current);
                let mut facts = observed.lock().unwrap();
                facts.requests.push(format!("{method} {path}"));
                let (status, data) = if path.ends_with("/enrollment") {
                    (
                        200,
                        json!({"version":1,"receiver":p,"control_epoch":0,"local_sequence":0,"snapshot_sequence":null,"server_time":chrono::Utc::now()}),
                    )
                } else if path == "/api/v1/companion/receivers/current" {
                    (200, p)
                } else if path
                    .starts_with("/api/v1/companion/connected/capabilities")
                {
                    (
                        200,
                        json!({"version":1,"contexts":["ordinary"],"actions":["play_selected"],"target_state":true,"command_lifecycle":true,"queue":false,"transfer":true,"reliable_transfer_version":2,"max_queue_entries":16,"max_event_page":32,"command_seconds":30,"execution_seconds":15}),
                    )
                } else if path.ends_with("/executor") {
                    if fail_registration.swap(false, Ordering::SeqCst) {
                        (503, json!({"code":"temporarily_unavailable"}))
                    } else {
                        (200, serde_json::from_slice(body).unwrap())
                    }
                } else if path.ends_with("/state") && method == "PUT" {
                    let snapshot: ReceiverSnapshot =
                        serde_json::from_slice(body).unwrap();
                    snapshot.validate().unwrap();
                    assert_eq!(snapshot.fence.incarnation, current);
                    assert!(snapshot.context.is_none());
                    assert_eq!(snapshot.state, RuntimeState::Idle);
                    assert!(
                        snapshot
                            .capabilities
                            .actions
                            .contains(&ActionKind::PlaySelected)
                    );
                    if fail_publication.swap(false, Ordering::SeqCst) {
                        (503, json!({"code":"temporarily_unavailable"}))
                    } else {
                        facts.snapshots.insert(current, snapshot.clone());
                        (200, serde_json::to_value(snapshot).unwrap())
                    }
                } else if path.ends_with("/close-previous-executor") {
                    let request: ClosePreviousExecutor =
                        serde_json::from_slice(body).unwrap();
                    assert_eq!(
                        request.previous_incarnation,
                        Uuid::from_u128(6)
                    );
                    assert!(matches!(
                        request.proof,
                        ExecutorClosureProof::ExclusiveProcessLock {
                            terminated_executor_instance_id: Some(_),
                            ..
                        }
                    ));
                    if let Some(first) = facts.first_closure_bytes.as_ref() {
                        assert_eq!(
                            first, body,
                            "closure retries retain exact saved bytes"
                        );
                    } else {
                        facts.first_closure_bytes = Some(body.to_vec());
                    }
                    if !facts.snapshots.contains_key(&current)
                        || fail_closure.swap(false, Ordering::SeqCst)
                    {
                        (409, json!({"code":"receiver_state_unavailable"}))
                    } else {
                        facts.closed = true;
                        (
                            200,
                            json!({"authority_retired":true,"effect_unknown":false,"requires_fresh_selection":true,"retired_operations":0}),
                        )
                    }
                } else if path.contains("/commands?after=") {
                    (200, json!({"after":0,"next_after":0,"events":[]}))
                } else if path.contains("/transfers?after=") {
                    (200, json!({"after":0,"next_after":0,"events":[]}))
                } else {
                    (200, read(path, true))
                };
                let envelope = if status == 200 {
                    json!({"status":"success","data":data})
                } else {
                    json!({"status":"error","error":data})
                };
                let text = envelope.to_string();
                write!(socket,"HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",text.len()).unwrap();
            }
        });
        Self {
            url,
            incarnation,
            facts,
            stop,
            reject_publication_once,
            reject_registration_once,
            reject_closure_once,
            join: Some(join),
        }
    }
}
impl Drop for HttpFixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.join.take().unwrap().join().unwrap();
    }
}
async fn deliver(runtime: &mut Runtime, player: &mut PlayerDomainState) {
    if let Some(mut outputs) =
        iced_runtime::task::into_stream(runtime.tick(player, None, None))
    {
        while let Some(action) = outputs.next().await {
            if let iced_runtime::Action::Output(message) = action {
                drop(runtime.update(message, player, None));
            }
        }
    }
}
async fn attach(
    url: String,
    root: PathBuf,
    incarnation: Uuid,
    lease: Arc<super::super::process_lifetime::ProcessLease>,
) -> Runtime {
    let api = Arc::new(api(url).await);
    let mut runtime = Runtime::attach_live(
        api.companion_session().await.unwrap(),
        root,
        incarnation,
    )
    .await
    .unwrap();
    runtime.set_source_api(Arc::new(ApiClientAdapter::new(api)));
    runtime.process_lifetime(Some(lease), true);
    runtime
}
#[tokio::test]
#[ignore = "subprocess helper for the disposable runtime restart regression"]
async fn startup_predecessor_process() {
    let root =
        PathBuf::from(std::env::var("FERREX_STARTUP_FIXTURE_ROOT").unwrap());
    let lease =
        super::super::process_lifetime::acquire(root.join("process")).unwrap();
    let mut runtime = attach(
        std::env::var("FERREX_STARTUP_FIXTURE_URL").unwrap(),
        root.join("journal"),
        Uuid::from_u128(6),
        lease,
    )
    .await;
    let mut player = PlayerDomainState::default();
    deliver(&mut runtime, &mut player).await;
    assert!(
        runtime.process_ready,
        "first startup registers without a predecessor"
    );
    assert!(player.video_opt.is_none());
    runtime.driver.take().unwrap().close().await.unwrap();
}

#[tokio::test]
#[ignore = "requires linked libmpv; fresh local HTTP enrollment and empty decoder only"]
async fn fresh_idle_startup_publishes_startable_native_state_without_history() {
    for fail_registration in [false, true] {
        let http = HttpFixture::start();
        http.reject_registration_once
            .store(fail_registration, Ordering::SeqCst);
        let temporary = tempfile::tempdir().unwrap();
        let lease = super::super::process_lifetime::acquire(
            temporary.path().join("process"),
        )
        .unwrap();
        let mut runtime = attach(
            http.url.clone(),
            temporary.path().join("journal"),
            Uuid::from_u128(6),
            lease,
        )
        .await;
        let mut player = PlayerDomainState::default();
        player.backend_request = BackendRequest::NativeWindowProbe;
        let until = Instant::now() + Duration::from_secs(8);
        let mut displayed = None;
        let mut warning = None;
        let mut saw_failure = false;
        while !runtime.bootstrap_published || !runtime.process_ready {
            assert!(
                Instant::now() < until,
                "fresh idle startup must become remotely startable"
            );
            deliver(&mut runtime, &mut player).await;
            if let Some(notice) = runtime.take_process_recovery_notice() {
                saw_failure |= notice != ProcessRecoveryNotice::Recovered;
                notice.apply(&mut displayed, &mut warning);
            }
            if fail_registration && !runtime.process_registered && saw_failure {
                assert!(
                    warning.is_none()
                        && displayed.is_none()
                        && !runtime.process_ready,
                    "automatic registration retries must stay silent and keep the remote gate closed"
                );
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert_eq!(saw_failure, fail_registration);
        assert!(
            warning.is_none() && displayed.is_none(),
            "registration after publication needs no notification"
        );
        let facts = http.facts.lock().unwrap();
        assert_eq!(facts.snapshots.len(), 1);
        let published = &facts.snapshots[&Uuid::from_u128(6)];
        assert!(
            published
                .capabilities
                .actions
                .contains(&ActionKind::PlaySelected)
        );
        assert_eq!(
            published.fence.local_generation,
            player.native_owner_identity().unwrap().generation().get()
        );
        assert_eq!(
            published.fence.control_epoch, 0,
            "use the actual fresh enrollment epoch"
        );
        assert!(
            !facts
                .requests
                .iter()
                .any(|r| r.ends_with("/close-previous-executor")
                    || r.contains("/authorize"))
        );
        assert!(player.current_media_id.is_none());
        drop(facts);
        let owner = player.native_owner_identity().unwrap();
        ferrex_player_playback::video::close_video(&mut player);
        let until = Instant::now() + Duration::from_secs(5);
        while player.take_companion_worker_join(owner).is_none() {
            assert!(Instant::now() < until);
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        runtime.driver.take().unwrap().close().await.unwrap();
    }
}

#[tokio::test]
#[ignore = "requires linked libmpv; empty native worker, local HTTP fixture and subprocess only"]
async fn fresh_idle_restart_publishes_before_retiring_predecessor_and_is_startable()
 {
    let http = HttpFixture::start();
    let temporary = tempfile::tempdir().unwrap();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "domains::companion_receiver::runtime::bootstrap_tests::startup_predecessor_process", "--ignored", "--nocapture"])
        .env("FERREX_STARTUP_FIXTURE_ROOT", temporary.path())
        .env("FERREX_STARTUP_FIXTURE_URL", &http.url)
        .status().unwrap();
    assert!(child.success());
    assert!(
        http.facts.lock().unwrap().snapshots.is_empty(),
        "the prior process actually exited before any snapshot"
    );
    http.incarnation.store(7, Ordering::SeqCst);
    http.reject_publication_once.store(true, Ordering::SeqCst);
    http.reject_closure_once.store(true, Ordering::SeqCst);
    let lease = super::super::process_lifetime::acquire(
        temporary.path().join("process"),
    )
    .unwrap();
    assert_eq!(
        lease
            .predecessors(&http.url, Uuid::from_u128(2), Uuid::from_u128(9))
            .len(),
        1
    );
    let mut runtime = attach(
        http.url.clone(),
        temporary.path().join("journal"),
        Uuid::from_u128(7),
        lease,
    )
    .await;
    let mut player = PlayerDomainState::default();
    player.backend_request = BackendRequest::NativeWindowProbe;
    let until = Instant::now() + Duration::from_secs(8);
    let mut displayed = None;
    let mut warning = None;
    let mut saw_failure = false;
    while Instant::now() < until {
        deliver(&mut runtime, &mut player).await;
        if let Some(notice) = runtime.take_process_recovery_notice() {
            saw_failure |= notice != ProcessRecoveryNotice::Recovered;
            notice.apply(&mut displayed, &mut warning);
        }
        let facts = http.facts.lock().unwrap();
        if saw_failure && !facts.closed {
            assert!(
                warning.is_none()
                    && displayed.is_none()
                    && !runtime.process_ready,
                "retries keep waiting for closure without asking the viewer to intervene"
            );
        }
        if facts.closed
            && facts.snapshots.contains_key(&Uuid::from_u128(7))
            && runtime.process_ready
        {
            break;
        }
        drop(facts);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let facts = http.facts.lock().unwrap();
    assert!(
        facts.closed && runtime.process_ready,
        "fresh native state must break startup recovery's publication cycle: {:?}",
        facts.requests
    );
    assert!(
        saw_failure,
        "exercise real publication and closure failures"
    );
    assert!(
        warning.is_none() && displayed.is_none(),
        "automatic recovery stays silent"
    );
    assert!(
        runtime
            .driver
            .as_ref()
            .unwrap()
            .snapshot()
            .records
            .is_empty()
    );
    let snapshot = &facts.snapshots[&Uuid::from_u128(7)];
    assert_eq!(
        snapshot.fence.local_generation,
        player.native_owner_identity().unwrap().generation().get()
    );
    assert!(
        snapshot
            .capabilities
            .actions
            .contains(&ActionKind::PlaySelected)
    );
    assert!(
        player.current_media_id.is_none(),
        "becoming startable cannot start media"
    );
    let state = facts
        .requests
        .iter()
        .position(|p| p.ends_with("/state"))
        .unwrap();
    let closure = facts
        .requests
        .iter()
        .position(|p| p.ends_with("/close-previous-executor"))
        .unwrap();
    assert!(
        state < closure,
        "closure cannot precede the actual bootstrap publication"
    );
    assert!(
        !facts.requests[..closure]
            .iter()
            .any(|r| r.contains("/commands?")
                || r.contains("/transfers?")
                || r.contains("/authorize")),
        "bootstrap cannot poll or authorize old operations"
    );
    drop(facts);
    let owner = player.native_owner_identity().unwrap();
    ferrex_player_playback::video::close_video(&mut player);
    let until = Instant::now() + Duration::from_secs(5);
    while player.take_companion_worker_join(owner).is_none() {
        assert!(Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    runtime.driver.take().unwrap().close().await.unwrap();
}
