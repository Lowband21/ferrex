use super::*;
use ferrex_core::{
    domain::content_access::ContentAccessSnapshot,
    player_prelude::UserPermissions,
};
use ferrex_player_api::{services::api::ApiService, testing::TestApiService};
use ferrex_player_auth::types::{AuthenticationFlow, AuthenticationMode};
use futures::StreamExt;
use std::sync::Arc;

async fn state() -> State {
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let user = api.fetch_current_user().await.unwrap();
    let mut state = State::new("http://127.0.0.1:9".into());
    state.api_service = api;
    state.is_authenticated = true;
    state.domains.auth.state.user_permissions = Some(UserPermissions {
        user_id: user.id,
        ..Default::default()
    });
    let now = chrono::Utc::now();
    state.content_access =
        Some(ferrex_player_api::testing::stubs::api::access_receipt(
            ContentAccessSnapshot {
                account_id: user.id,
                server_id: Uuid::new_v4(),
                policy_revision: 1,
                corpus_revision: 1,
                permitted_library_ids: vec![],
                verified_at: now,
                expires_at: now + chrono::Duration::hours(1),
            },
        ));
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user,
        mode: AuthenticationMode::Online,
    };
    crate::connection::testing::bind(&mut state);
    state
}

fn allow(state: &mut State) {
    state
        .domains
        .auth
        .state
        .user_permissions
        .as_mut()
        .unwrap()
        .permissions
        .insert("libraries:scan".into(), true);
}

async fn response(task: Task<LibraryMessage>) -> LibraryMessage {
    let mut stream =
        iced_runtime::task::into_stream(task).expect("request dispatched");
    while let Some(action) = stream.next().await {
        if let iced_runtime::Action::Output(message) = action {
            return message;
        }
    }
    panic!("request emitted no result")
}

fn apply(state: &mut State, message: LibraryMessage) {
    let _ = crate::domains::library::update::update_library(state, message);
}

#[tokio::test]
async fn scan_monitor_transport_denial_is_scoped_and_server_failures_remain_visible()
 {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let server = std::thread::spawn(move || {
        for status in [403, 200, 500] {
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            let mut socket = loop {
                if let Ok((socket, _)) = listener.accept() {
                    break socket;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "missing expected monitoring request"
                );
                std::thread::sleep(Duration::from_millis(5));
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = [0; 4096];
            let n = socket.read(&mut bytes).unwrap();
            assert!(
                String::from_utf8_lossy(&bytes[..n])
                    .starts_with("GET /api/v1/scan/active ")
            );
            observed.fetch_add(1, Ordering::SeqCst);
            let body = if status == 200 {
                r#"{"status":"success","data":{"scans":[],"count":0}}"#
            } else {
                "denied or unavailable"
            };
            write!(socket,"HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    let mut state = state().await;
    state.server_url = url.clone();
    state.api_service =
        Arc::new(ferrex_player_api::adapters::ApiClientAdapter::new(
            Arc::new(ferrex_player_api::ApiClient::new(url)),
        ));
        crate::connection::testing::bind(&mut state);
    assert!(iced_runtime::task::into_stream(fetch(&mut state)).is_none());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    allow(&mut state);
    let library_id = ferrex_core::player_prelude::LibraryId(Uuid::new_v4());
    state.domains.library.state.begin_scan_start(
        library_id,
        ferrex_core::player_prelude::ScanRunMode::Manual,
    );
    let message = response(fetch(&mut state)).await;
    apply(&mut state, message);
    assert!(state.scan_monitor.denied);
    assert!(state.domains.ui.state.error_message.is_none());
    assert_eq!(
        state.domains.library.state.pending_scan_starts.len(),
        1,
        "per-library command remains pending"
    );
    assert!(iced_runtime::task::into_stream(fetch(&mut state)).is_none());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    ferrex_player_api::testing::stubs::api::edit_receipt(
        state.content_access.as_mut().unwrap(),
        |a| a.policy_revision += 1,
    );
    crate::connection::testing::bind(&mut state);
    let message = response(fetch(&mut state)).await;
    assert!(matches!(
        &message,
        LibraryMessage::ScanMonitorCompleted {
            outcome: ScanMonitorOutcome::Ready(_),
            ..
        }
    ));
    apply(&mut state, message);
    assert!(!state.scan_monitor.denied);
    assert!(state.domains.ui.state.error_message.is_none());
    let message = response(fetch(&mut state)).await;
    apply(&mut state, message);
    assert!(
        state
            .domains
            .ui
            .state
            .error_message
            .as_ref()
            .unwrap()
            .contains("500")
    );
    assert!(state.scan_monitor.last_error.is_some());
    apply(
        &mut state,
        LibraryMessage::ScanCommandFailed {
            library_id: Some(library_id),
            error: "explicit command failed".into(),
        },
    );
    assert_eq!(
        state.domains.ui.state.error_message.as_deref(),
        Some("explicit command failed")
    );
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    server.join().unwrap();
}

#[tokio::test]
async fn scan_monitor_late_results_cannot_cross_grants_or_permissions() {
    let mut state = state().await;
    allow(&mut state);
    let old = response(fetch(&mut state)).await;
    ferrex_player_api::testing::stubs::api::edit_receipt(
        state.content_access.as_mut().unwrap(),
        |a| a.policy_revision += 1,
    );
    crate::connection::testing::bind(&mut state);
    let current = fetch(&mut state);
    let request = state.scan_monitor.request_id;
    apply(&mut state, old);
    assert_eq!(state.scan_monitor.request_id, request);
    assert!(!state.scan_monitor.denied);
    let current = response(current).await;
    state
        .domains
        .auth
        .state
        .user_permissions
        .as_mut()
        .unwrap()
        .permissions
        .clear();
    apply(&mut state, current);
    assert!(state.scan_monitor.request_id.is_none());
    assert!(state.domains.library.state.active_scans.is_empty());
    assert!(state.domains.ui.state.error_message.is_none());
    allow(&mut state);
    let old = response(fetch(&mut state)).await;
    state.server_url = "http://different-server.invalid".into();
    crate::connection::testing::bind(&mut state);
    apply(&mut state, old);
    assert!(state.scan_monitor.request_id.is_none());
    assert!(state.domains.ui.state.error_message.is_none());
}

/// D6: each periodic verification reads the active scans again, as the
/// former 30 s check did, so a scan scheduled on the server or started on
/// another device shows its progress.
#[tokio::test]
async fn each_periodic_verification_reads_the_active_scans_again() {
    use crate::connection::{Message, Outcome, testing};
    let mut state = state().await;
    allow(&mut state);
    // A grant the lifecycle verifies again 0.6 s after each verification.
    let mut grant = state.content_access.as_deref().cloned().unwrap();
    grant.verified_at = chrono::Utc::now();
    grant.expires_at =
        grant.verified_at + chrono::Duration::milliseconds(10_600);
    drop(testing::reverify(&mut state, Ok(grant.clone())));
    assert!(state.scan_monitor.request_id.is_none());
    let wake = state.connection.wake_at_us().unwrap();
    let wait = wake.saturating_sub(crate::host_now().mono_us);
    tokio::time::sleep(std::time::Duration::from_micros(wait + 50_000)).await;
    let sample = crate::connection::clock(
        &mut state,
        crate::host_now().mono_us,
        ferrex_player_foundation::host_clock::monotonic_us(),
    );
    drop(crate::connection::settle(&mut state, sample));
    let Some(testing::Pending::Verify(op, nonce)) =
        testing::take_pending(&mut state)
    else {
        panic!("the periodic verification");
    };
    grant.verified_at = chrono::Utc::now();
    grant.expires_at = grant.verified_at + chrono::Duration::hours(1);
    let outcome = Outcome::Verified(Box::new(
        ferrex_player_api::content_access::VerifyReply {
            lease: ferrex_presentation::access_lease::LeaseReply::Lease {
                version: 2,
                request_nonce: nonce,
                server_now: grant
                    .verified_at
                    .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
            },
            snapshot: grant,
            started_mono_us: crate::host_now().mono_us,
        },
    ));
    let answered =
        crate::connection::update(&mut state, Message::Done { op, outcome });
    drop(crate::connection::settle(&mut state, answered));
    assert!(state.connection.network_actions());
    assert!(
        state.scan_monitor.request_id.is_some(),
        "the active scans are read again"
    );
}

use ferrex_core::player_prelude::{
    LibraryId, ScanLifecycleStatus, ScanRunMode, ScanSnapshotDto,
};
fn snapshot(status: ScanLifecycleStatus) -> ScanSnapshotDto {
    let scan_id = Uuid::now_v7();
    let library_id = LibraryId::new();
    ScanSnapshotDto {
        scan_id,
        library_id,
        status,
        mode: ScanRunMode::Manual,
        completed_items: 0,
        total_items: 3,
        validated_items: 0,
        known_unchanged_items: 0,
        skipped_items: 0,
        failed_items: 0,
        needs_attention_items: 0,
        retrying_items: 0,
        correlation_id: scan_id,
        idempotency_key: "scan:test:1".into(),
        run_key: ScanRunMode::Manual.run_key(library_id),
        disposition: None,
        current_path: None,
        started_at: chrono::Utc::now(),
        terminal_at: None,
        sequence: 1,
        reason_details: Vec::new(),
    }
}

#[tokio::test]
async fn scan_monitor_authority_loss_clears_resident_data_and_rejects_late_results()
 {
    for change in [
        "policy",
        "server",
        "account",
        "api-session",
        "permission",
        "expiry",
        "login",
        "logout",
    ] {
        let mut state = state().await;
        allow(&mut state);
        let task = fetch(&mut state);
        let id = state.scan_monitor.request_id.unwrap();
        drop(task);
        complete(
            &mut state,
            id,
            ScanMonitorOutcome::Ready(vec![snapshot(
                ScanLifecycleStatus::Running,
            )]),
        );
        assert_eq!(state.domains.library.state.active_scans.len(), 1);
        let late = response(fetch(&mut state)).await;
        match change {
            "policy" => ferrex_player_api::testing::stubs::api::edit_receipt(
                state.content_access.as_mut().unwrap(),
                |a| a.policy_revision += 1,
            ),
            "server" => state.server_url = "http://other.invalid".into(),
            "account" => {
                if let AuthenticationFlow::Authenticated { user, .. } =
                    &mut state.domains.auth.state.auth_flow
                {
                    user.id = Uuid::new_v4();
                }
            }
            "api-session" => {
                state.api_service =
                    Arc::new(TestApiService::new("http://127.0.0.1:9"))
            }
            "permission" => state
                .domains
                .auth
                .state
                .user_permissions
                .as_mut()
                .unwrap()
                .permissions
                .clear(),
            "expiry" => ferrex_player_api::testing::stubs::api::edit_receipt(
                state.content_access.as_mut().unwrap(),
                |a| {
                    a.expires_at =
                        chrono::Utc::now() - chrono::Duration::seconds(1)
                },
            ),
            "login" => {
                let AuthenticationFlow::Authenticated { user, .. } =
                    &state.domains.auth.state.auth_flow
                else {
                    unreachable!()
                };
                let event=crate::common::messages::CrossDomainEvent::UserAuthenticated(user.clone(),state.domains.auth.state.user_permissions.clone().unwrap());
                let _ = crate::common::messages::cross_domain::handle_event(
                    &mut state, event,
                );
            }
            "logout" => {
                let _ = crate::common::messages::cross_domain::handle_event(
                    &mut state,
                    crate::common::messages::CrossDomainEvent::UserLoggedOut,
                );
            }
            _ => unreachable!(),
        }
        crate::connection::testing::bind(&mut state);
        apply(&mut state, late);
        assert!(
            state.domains.library.state.active_scans.is_empty(),
            "{change}"
        );
        assert!(state.scan_monitor.request_id.is_none(), "{change}");
        assert!(state.domains.ui.state.error_message.is_none(), "{change}");
    }
}
