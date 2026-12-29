//! Actual-manager regressions: loopback HTTP and disposable storage only.
use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Notify;

#[tokio::test]
async fn endpoint_retirement_fences_refresh_without_deleting_credentials_or_logging_out()
 {
    let server = Server::start().await;
    let tmp = TempDir::new().unwrap();
    let fresh = manager(&tmp, &server.url);
    let stored = seed(&fresh, &server).await;
    fresh.apply_stored_auth(stored).await.unwrap();
    let original = tokio::fs::read(fresh.auth_storage.cache_path())
        .await
        .unwrap();
    server.pause_refresh.store(true, Ordering::SeqCst);
    let refreshing = {
        let fresh = fresh.clone();
        tokio::spawn(async move { fresh.refresh_access_token().await })
    };
    tokio::time::timeout(
        Duration::from_secs(5),
        server.refresh_started.notified(),
    )
    .await
    .unwrap();
    let barrier = fresh.retire_endpoint();
    assert!(fresh.api_client.is_retired());
    assert!(fresh.api_client.get_token().await.is_none());
    barrier.await;
    assert!(fresh.logout().await.is_err());
    assert!(fresh.reset_local_auth_state().await.is_err());
    server.refresh_release.notify_one();
    assert!(
        tokio::time::timeout(Duration::from_secs(5), refreshing)
            .await
            .unwrap()
            .unwrap()
            .is_err()
    );
    assert!(!fresh.auth_state.is_authenticated());
    assert_eq!(
        tokio::fs::read(fresh.auth_storage.cache_path())
            .await
            .unwrap(),
        original
    );
    assert!(
        !server
            .requests
            .lock()
            .await
            .iter()
            .any(|r| r.path == v1::auth::LOGOUT)
    );
    let before = server.requests.lock().await.len();
    assert!(
        fresh
            .api_client
            .get::<serde_json::Value>(v1::users::CURRENT)
            .await
            .is_err()
    );
    assert_eq!(server.requests.lock().await.len(), before);
}

#[derive(Debug)]
struct Request {
    path: String,
    authorization: Vec<String>,
    body: serde_json::Value,
}

struct Server {
    url: String,
    user: User,
    requests: Arc<Mutex<Vec<Request>>>,
    expired: Arc<AtomicBool>,
    fails: Arc<AtomicBool>,
    refresh_status: Arc<AtomicUsize>,
    logout_status: Arc<AtomicUsize>,
    pause_logout: Arc<AtomicBool>,
    logout_release: Arc<Notify>,
    refresh_started: Arc<Notify>,
    refresh_release: Arc<Notify>,
    pause_refresh: Arc<AtomicBool>,
    login_started: Arc<Notify>,
    login_release: Arc<Notify>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn token(user_id: Uuid, generation: usize) -> AuthToken {
    AuthToken {
        access_token: format!("access-{generation}"),
        refresh_token: format!("refresh-{generation}"),
        expires_in: 900,
        session_id: Some(Uuid::now_v7()),
        device_session_id: Some(user_id),
        user_id: Some(user_id),
        scope: SessionScope::Full,
    }
}

fn permissions(user_id: Uuid) -> UserPermissions {
    UserPermissions {
        user_id,
        roles: vec![],
        permissions: Default::default(),
        permission_details: None,
    }
}

async fn read_request(socket: &mut tokio::net::TcpStream) -> Request {
    let mut bytes = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        let n = socket.read(&mut chunk).await.unwrap();
        assert_ne!(n, 0, "request ended prematurely");
        bytes.extend_from_slice(&chunk[..n]);
        if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&bytes[..end]);
            let length = head
                .lines()
                .filter_map(|l| l.split_once(':'))
                .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                .map(|(_, v)| v.trim().parse::<usize>().unwrap())
                .unwrap_or(0);
            if bytes.len() >= end + 4 + length {
                return Request {
                    path: head
                        .lines()
                        .next()
                        .unwrap()
                        .split_whitespace()
                        .nth(1)
                        .unwrap()
                        .into(),
                    authorization: head
                        .lines()
                        .filter_map(|l| l.split_once(':'))
                        .filter(|(k, _)| {
                            k.eq_ignore_ascii_case("authorization")
                        })
                        .map(|(_, v)| v.trim().into())
                        .collect(),
                    body: if length == 0 {
                        serde_json::Value::Null
                    } else {
                        serde_json::from_slice(
                            &bytes[end + 4..end + 4 + length],
                        )
                        .unwrap()
                    },
                };
            }
        }
    }
}

impl Server {
    async fn start() -> Self {
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let user = User {
            id: Uuid::now_v7(),
            username: "isolated".into(),
            display_name: "Isolated".into(),
            avatar_url: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            last_login: None,
            is_active: true,
            email: None,
            preferences: Default::default(),
        };
        let requests = Arc::new(Mutex::new(Vec::new()));
        let expired = Arc::new(AtomicBool::new(false));
        let fails = Arc::new(AtomicBool::new(false));
        let refresh_status = Arc::new(AtomicUsize::new(200));
        let logout_status = Arc::new(AtomicUsize::new(204));
        let pause_logout = Arc::new(AtomicBool::new(false));
        let logout_release = Arc::new(Notify::new());
        let refresh_started = Arc::new(Notify::new());
        let refresh_release = Arc::new(Notify::new());
        let pause_refresh = Arc::new(AtomicBool::new(false));
        let login_started = Arc::new(Notify::new());
        let login_release = Arc::new(Notify::new());
        let generation = Arc::new(AtomicUsize::new(0));
        let task = {
            let fails = fails.clone();
            let logout_status = logout_status.clone();
            let pause_logout = pause_logout.clone();
            let logout_release = logout_release.clone();
            let login_started = login_started.clone();
            let login_release = login_release.clone();
            let (
                requests,
                expired,
                refresh_status,
                refresh_started,
                refresh_release,
                pause_refresh,
                user,
            ) = (
                requests.clone(),
                expired.clone(),
                refresh_status.clone(),
                refresh_started.clone(),
                refresh_release.clone(),
                pause_refresh.clone(),
                user.clone(),
            );
            tokio::spawn(async move {
                let mut connections = tokio::task::JoinSet::new();
                loop {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let (
                        requests,
                        expired,
                        refresh_status,
                        refresh_started,
                        refresh_release,
                        pause_refresh,
                        user,
                        generation,
                    ) = (
                        requests.clone(),
                        expired.clone(),
                        refresh_status.clone(),
                        refresh_started.clone(),
                        refresh_release.clone(),
                        pause_refresh.clone(),
                        user.clone(),
                        generation.clone(),
                    );
                    let fails = fails.clone();
                    let login_started = login_started.clone();
                    let login_release = login_release.clone();
                    let logout_status = logout_status.clone();
                    let pause_logout = pause_logout.clone();
                    let logout_release = logout_release.clone();
                    connections.spawn(async move {
                        let request = read_request(&mut socket).await;
                        let path = request.path.clone();
                        let pause_login = request.body["username"] == "paused";
                        // A renewal ends the one that was saved before.
                        let used_up = generation.load(Ordering::SeqCst) > 0
                            && request.authorization == ["Bearer access-0"];
                        requests.lock().await.push(request);
                        let (status, data) = match path.as_str() {
                            v1::auth::REFRESH => {
                                refresh_started.notify_one();
                                if pause_refresh.load(Ordering::SeqCst) { refresh_release.notified().await; }
                                let status = refresh_status.load(Ordering::SeqCst);
                                if status == 200 {
                                    expired.store(false, Ordering::SeqCst);
                                    let n = generation.fetch_add(1, Ordering::SeqCst) + 1;
                                    (status, serde_json::to_value(token(user.id, n)).unwrap())
                                } else { (status, serde_json::Value::Null) }
                            }
                            v1::auth::device::LOGIN => {
                                let n = generation.fetch_add(1, Ordering::SeqCst) + 1;
                                let token = token(user.id, n);
                                if pause_login {
                                    login_started.notify_one();
                                    login_release.notified().await;
                                }
                                (200, serde_json::to_value(token).unwrap())
                            },
                            v1::auth::LOGOUT => {
                                if pause_logout.load(Ordering::SeqCst) {
                                    logout_release.notified().await;
                                    expired.store(true, Ordering::SeqCst);
                                }
                                (logout_status.load(Ordering::SeqCst), serde_json::Value::Null)
                            },
                            v1::users::CURRENT if used_up || expired.load(Ordering::SeqCst) => (401, serde_json::Value::Null),
                            v1::users::CURRENT if fails.load(Ordering::SeqCst) => (500, serde_json::Value::Null),
                            v1::users::CURRENT => (200, serde_json::to_value(&user).unwrap()),
                            v1::roles::MY_PERMISSIONS => (200, serde_json::to_value(permissions(user.id)).unwrap()),
                            _ => (404, serde_json::Value::Null),
                        };
                        let body = if status == 204 { String::new() } else { json!({"status":"success", "data":data}).to_string() };
                        let response = format!("HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                        socket.write_all(response.as_bytes()).await.unwrap();
                    });
                }
            })
        };
        Self {
            url,
            user,
            requests,
            expired,
            fails,
            refresh_status,
            logout_status,
            pause_logout,
            logout_release,
            refresh_started,
            refresh_release,
            pause_refresh,
            login_started,
            login_release,
            task,
        }
    }
}

fn manager(tmp: &TempDir, url: &str) -> AuthManager {
    AuthManager::with_context(
        ApiClient::new(url.into()),
        Arc::new(AuthStorage::with_cache_path(tmp.path().join("auth.enc"))),
        tmp.path().join("device.json"),
    )
}

async fn seed(manager: &AuthManager, server: &Server) -> StoredAuth {
    let fingerprint = manager.device_auth_cache_fingerprint().await.unwrap();
    let mut user = server.user.clone();
    user.preferences.auto_login_enabled = true;
    let stored = StoredAuth {
        token: token(user.id, 0),
        permissions: Some(permissions(user.id)),
        user,
        server_url: server.url.clone(),
        stored_at: Utc::now(),
        device_trust_expires_at: Some(Utc::now() + chrono::Duration::days(10)),
        refresh_token: Some("refresh-0".into()),
    };
    manager
        .auth_storage
        .set_auto_login(&stored.user.id, true)
        .await
        .unwrap();
    manager
        .auth_storage
        .save_auth(&stored, &fingerprint)
        .await
        .unwrap();
    stored
}

async fn reload(manager: &AuthManager) -> StoredAuth {
    manager
        .auth_storage
        .load_auth(&manager.device_auth_cache_fingerprint().await.unwrap())
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn expired_restart_rotates_durably_and_second_restart_uses_rotated_refresh()
 {
    let server = Server::start().await;
    let tmp = TempDir::new().unwrap();
    let initial = manager(&tmp, &server.url);
    let stored = seed(&initial, &server).await;
    let trust = stored.device_trust_expires_at;
    drop(initial);
    for generation in 1..=2 {
        server.expired.store(true, Ordering::SeqCst);
        let fresh = manager(&tmp, &server.url);
        fresh.apply_stored_auth(reload(&fresh).await).await.unwrap();
        assert!(fresh.auth_state.is_authenticated());
        let disk = reload(&fresh).await;
        assert_eq!(disk.token.refresh_token, format!("refresh-{generation}"));
        assert_eq!(disk.device_trust_expires_at, trust);
    }
    let requests = server.requests.lock().await;
    let refreshes: Vec<_> = requests
        .iter()
        .filter(|r| r.path == v1::auth::REFRESH)
        .collect();
    assert_eq!(refreshes.len(), 2);
    assert_eq!(refreshes[0].body["refresh_token"], "refresh-0");
    assert_eq!(refreshes[1].body["refresh_token"], "refresh-1");
    let authorized: Vec<_> = requests
        .iter()
        .filter(|r| {
            r.path == v1::users::CURRENT || r.path == v1::roles::MY_PERMISSIONS
        })
        .map(|r| r.authorization.clone())
        .collect();
    assert_eq!(
        authorized,
        [0, 0, 1, 1, 1, 1, 2, 2]
            .map(|generation| vec![format!("Bearer access-{generation}")])
    );
}

#[tokio::test]
async fn valid_restart_preserves_trust_without_refresh() {
    let server = Server::start().await;
    let tmp = TempDir::new().unwrap();
    let fresh = manager(&tmp, &server.url);
    let stored = seed(&fresh, &server).await;
    let trust = stored.device_trust_expires_at;
    let path = fresh.auth_storage().cache_path().clone();
    let before = tokio::fs::read(&path).await.unwrap();
    fresh.apply_stored_auth(stored).await.unwrap();
    assert_eq!(
        tokio::fs::read(&path).await.unwrap(),
        before,
        "unchanged identity should not re-encrypt the cache"
    );
    assert_eq!(reload(&fresh).await.device_trust_expires_at, trust);
    assert!(
        server
            .requests
            .lock()
            .await
            .iter()
            .all(|r| r.path != v1::auth::REFRESH)
    );
}

#[tokio::test]
async fn restored_permissions_are_revalidated_and_changes_are_persisted() {
    let server = Server::start().await;
    let tmp = TempDir::new().unwrap();
    let fresh = manager(&tmp, &server.url);
    let mut stored = seed(&fresh, &server).await;
    stored
        .permissions
        .as_mut()
        .unwrap()
        .permissions
        .insert("removed".into(), true);
    let fingerprint = fresh.device_auth_cache_fingerprint().await.unwrap();
    fresh
        .auth_storage()
        .save_auth(&stored, &fingerprint)
        .await
        .unwrap();
    fresh.apply_stored_auth(reload(&fresh).await).await.unwrap();
    let restored = reload(&fresh).await;
    assert_eq!(
        restored.permissions.unwrap().permissions,
        permissions(server.user.id).permissions
    );
}

#[tokio::test]
async fn unremembered_login_refresh_and_validation_never_create_token_cache() {
    let server = Server::start().await;
    let tmp = TempDir::new().unwrap();
    let fresh = manager(&tmp, &server.url);
    fresh
        .authenticate_device("isolated".into(), "fake-password".into(), false)
        .await
        .unwrap();
    fresh.refresh_access_token().await.unwrap();
    fresh.validate_session().await.unwrap();
    fresh.save_current_auth().await.unwrap();
    assert!(fresh.auth_state.is_authenticated());
    assert!(!fresh.auth_storage.cache_path().exists());
    let restarted = manager(&tmp, &server.url);
    assert!(
        restarted
            .auth_storage
            .load_auth(
                &restarted.device_auth_cache_fingerprint().await.unwrap()
            )
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn refresh_failures_are_classified_and_only_clear_session_clears_the_cache()
 {
    // The connection lifecycle reads the failure (D6): a refused refresh is a
    // 401 and shows the login expired, whose ClearSession forgets the stored
    // session; a server error is transient and keeps it.
    for status in [500, 401, 403] {
        let server = Server::start().await;
        let tmp = TempDir::new().unwrap();
        let fresh = manager(&tmp, &server.url);
        let stored = seed(&fresh, &server).await;
        let before = tokio::fs::read(fresh.auth_storage.cache_path())
            .await
            .unwrap();
        server.expired.store(true, Ordering::SeqCst);
        server.refresh_status.store(status, Ordering::SeqCst);
        let error = fresh.apply_stored_auth(stored).await.unwrap_err();
        assert!(!fresh.auth_state.is_authenticated());
        assert!(fresh.api_client.get_token().await.is_none());
        assert_eq!(
            error.session_failure(),
            crate::errors::SessionFailure::Status(if status == 500 {
                500
            } else {
                401
            })
        );
        assert_eq!(
            tokio::fs::read(fresh.auth_storage.cache_path())
                .await
                .unwrap(),
            before,
            "the manager decides nothing about the stored session"
        );
        if status != 500 {
            fresh.forget_session().await.unwrap();
            assert!(!fresh.auth_storage.cache_path().exists());
        }
    }
}

#[tokio::test]
async fn server_mismatch_sends_nothing_and_preserves_saved_context() {
    let server = Server::start().await;
    let tmp = TempDir::new().unwrap();
    let fresh = manager(&tmp, &server.url);
    let mut stored = seed(&fresh, &server).await;
    let before = tokio::fs::read(fresh.auth_storage.cache_path())
        .await
        .unwrap();
    stored.server_url = "https://other.invalid".into();
    assert!(fresh.apply_stored_auth(stored).await.is_err());
    assert!(server.requests.lock().await.is_empty());
    assert!(fresh.api_client.get_token().await.is_none());
    assert_eq!(
        tokio::fs::read(fresh.auth_storage.cache_path())
            .await
            .unwrap(),
        before
    );
}

#[tokio::test]
async fn logout_and_reset_fence_a_paused_refresh_and_logout_keeps_original_bearer()
 {
    for reset in [false, true] {
        let server = Server::start().await;
        let tmp = TempDir::new().unwrap();
        let fresh = manager(&tmp, &server.url);
        let stored = seed(&fresh, &server).await;
        fresh.apply_stored_auth(stored).await.unwrap();
        server.pause_refresh.store(true, Ordering::SeqCst);
        let refreshing = {
            let fresh = fresh.clone();
            tokio::spawn(async move { fresh.refresh_access_token().await })
        };
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            server.refresh_started.notified(),
        )
        .await
        .unwrap();
        if reset {
            fresh.reset_local_auth_state().await.unwrap();
        } else {
            fresh.logout().await.unwrap();
        }
        server.refresh_release.notify_one();
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(5), refreshing)
                .await
                .unwrap()
                .unwrap()
                .is_err()
        );
        assert!(!fresh.auth_state.is_authenticated());
        assert!(fresh.api_client.get_token().await.is_none());
        assert!(!fresh.auth_storage.cache_path().exists());
        if !reset {
            let requests = server.requests.lock().await;
            let logout = requests
                .iter()
                .find(|r| r.path == v1::auth::LOGOUT)
                .unwrap();
            assert_eq!(logout.authorization, vec!["Bearer access-0"]);
        }
    }
}

#[tokio::test]
async fn revoked_session_retirement_fences_refresh_without_logout_or_device_reset()
 {
    let server = Server::start().await;
    let tmp = TempDir::new().unwrap();
    let fresh = manager(&tmp, &server.url);
    let stored = seed(&fresh, &server).await;
    fresh.apply_stored_auth(stored).await.unwrap();
    let session = fresh.api_client.admin_session().unwrap();
    let identity = tokio::fs::read(&fresh.identity_path).await.unwrap();
    fresh.ensure_device_signing_key().await.unwrap();
    let key = fresh.auth_storage.load_device_key().await.unwrap().unwrap();
    server.logout_status.store(401, Ordering::SeqCst);
    server.pause_refresh.store(true, Ordering::SeqCst);
    let refreshing = {
        let fresh = fresh.clone();
        tokio::spawn(async move { fresh.refresh_access_token().await })
    };
    tokio::time::timeout(
        Duration::from_secs(5),
        server.refresh_started.notified(),
    )
    .await
    .unwrap();

    let retirement = fresh.retire_revoked_session(&session).await.unwrap();
    assert!(retirement.is_current());
    assert!(retirement.cleanup_error().is_none());
    assert!(!fresh.auth_state.is_authenticated());
    assert!(fresh.api_client.get_token().await.is_none());
    assert!(!fresh.auth_storage.cache_path().exists());
    assert!(
        !fresh
            .auth_storage
            .is_auto_login_enabled(&server.user.id)
            .await
            .unwrap()
    );
    assert_eq!(
        tokio::fs::read(&fresh.identity_path).await.unwrap(),
        identity
    );
    assert_eq!(
        fresh.auth_storage.load_device_key().await.unwrap().unwrap(),
        key
    );
    server.refresh_release.notify_one();
    assert!(
        tokio::time::timeout(Duration::from_secs(5), refreshing)
            .await
            .unwrap()
            .unwrap()
            .is_err()
    );
    assert!(fresh.api_client.get_token().await.is_none());
    assert!(!fresh.auth_storage.cache_path().exists());
    assert!(
        !server
            .requests
            .lock()
            .await
            .iter()
            .any(|r| r.path == v1::auth::LOGOUT)
    );
}

#[tokio::test]
async fn revoked_session_retirement_ignores_other_clients_and_newer_login_attempts()
 {
    let server = Server::start().await;
    let tmp = TempDir::new().unwrap();
    let fresh = manager(&tmp, &server.url);
    let stored = seed(&fresh, &server).await;
    fresh.apply_stored_auth(stored).await.unwrap();
    let old_session = fresh.api_client.admin_session().unwrap();
    let other_tmp = TempDir::new().unwrap();
    let other = manager(&other_tmp, &server.url);
    let stored = seed(&other, &server).await;
    other.apply_stored_auth(stored).await.unwrap();
    // The origin and bearer match, but the manager/client ownership does not.
    assert!(
        fresh
            .retire_revoked_session(&other.api_client.admin_session().unwrap())
            .await
            .is_none()
    );
    assert!(fresh.auth_state.is_authenticated());
    assert!(fresh.auth_storage.cache_path().exists());

    fresh
        .authenticate_device("replacement".into(), "fake-password".into(), true)
        .await
        .unwrap();
    let current_token =
        fresh.api_client.get_token().await.unwrap().access_token;
    assert!(fresh.retire_revoked_session(&old_session).await.is_none());
    assert_eq!(
        fresh.api_client.get_token().await.unwrap().access_token,
        current_token
    );
    assert!(fresh.auth_state.is_authenticated());
    assert!(fresh.auth_storage.cache_path().exists());

    let session = fresh.api_client.admin_session().unwrap();
    let retirement = fresh.retire_revoked_session(&session).await.unwrap();
    assert!(retirement.is_current());
    let logging_in = {
        let fresh = fresh.clone();
        tokio::spawn(async move {
            fresh
                .authenticate_device(
                    "paused".into(),
                    "fake-password".into(),
                    false,
                )
                .await
        })
    };
    tokio::time::timeout(
        Duration::from_secs(5),
        server.login_started.notified(),
    )
    .await
    .unwrap();
    // A late UI completion must not clear a login that has started but not finished.
    assert!(!retirement.is_current());
    server.login_release.notify_one();
    tokio::time::timeout(Duration::from_secs(5), logging_in)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(fresh.auth_state.is_authenticated());
}

#[tokio::test]
async fn unconfirmed_password_outcome_clears_only_its_local_login_without_late_global_revocation()
 {
    for replacement_before_outcome in [false, true] {
        let server = Server::start().await;
        let tmp = TempDir::new().unwrap();
        let fresh = manager(&tmp, &server.url);
        let stored = seed(&fresh, &server).await;
        fresh.apply_stored_auth(stored).await.unwrap();
        let original = fresh.api_client.admin_session().unwrap();
        // Any accidental global logout would wait here, then invalidate the
        // replacement session after the client's request has timed out.
        server.pause_logout.store(true, Ordering::SeqCst);
        let outcome = Arc::new(Notify::new());
        let completing = {
            let fresh = fresh.clone();
            let outcome = outcome.clone();
            tokio::spawn(async move {
                outcome.notified().await;
                fresh.end_unconfirmed_session(&original).await
            })
        };
        if replacement_before_outcome {
            fresh
                .authenticate_device(
                    "replacement".into(),
                    "fake-password".into(),
                    false,
                )
                .await
                .unwrap();
        }
        outcome.notify_one();
        let retirement =
            tokio::time::timeout(Duration::from_secs(5), completing)
                .await
                .unwrap()
                .unwrap();
        assert_eq!(retirement.is_none(), replacement_before_outcome);
        if !replacement_before_outcome {
            assert!(fresh.api_client.get_token().await.is_none());
            assert!(!fresh.auth_state.is_authenticated());
            assert!(!fresh.auth_storage.cache_path().exists());
            assert!(retirement.as_ref().unwrap().cleanup_error().is_none());
            fresh
                .authenticate_device(
                    "replacement".into(),
                    "fake-password".into(),
                    false,
                )
                .await
                .unwrap();
        }
        // Release the delayed-server trap after the newer login, then validate
        // it through real HTTP. No old global revocation was dispatched.
        server.logout_release.notify_waiters();
        assert!(fresh.auth_state.is_authenticated());
        assert_eq!(
            fresh.validate_session().await.unwrap().0.id,
            server.user.id
        );
        assert!(retirement.is_none_or(|receipt| !receipt.is_current()));
        let requests = server.requests.lock().await;
        assert!(!requests.iter().any(|r| r.path == v1::auth::LOGOUT));
        assert!(!requests.iter().any(|r| r.path == v1::auth::REFRESH));
        assert_eq!(
            requests
                .iter()
                .filter(|r| r.path == v1::auth::device::LOGIN)
                .count(),
            1
        );
    }
}

#[tokio::test]
async fn ordinary_logout_still_reports_unconfirmed_remote_revocation() {
    let server = Server::start().await;
    let tmp = TempDir::new().unwrap();
    let fresh = manager(&tmp, &server.url);
    let stored = seed(&fresh, &server).await;
    fresh.apply_stored_auth(stored).await.unwrap();
    server.logout_status.store(401, Ordering::SeqCst);
    let error = fresh.logout().await.unwrap_err();
    assert!(
        error
            .to_string()
            .contains("server sign-out could not be confirmed")
    );
    assert!(!fresh.auth_state.is_authenticated());
    assert!(fresh.api_client.get_token().await.is_none());
    assert!(!fresh.auth_storage.cache_path().exists());
    let requests = server.requests.lock().await;
    let logouts: Vec<_> = requests
        .iter()
        .filter(|r| r.path == v1::auth::LOGOUT)
        .collect();
    assert_eq!(logouts.len(), 1);
    assert_eq!(logouts[0].authorization, vec!["Bearer access-0"]);
    assert!(!requests.iter().any(|r| r.path == v1::auth::REFRESH));
}

#[tokio::test]
async fn reset_then_password_login_persists_new_identity_and_key_across_restart()
 {
    let server = Server::start().await;
    let tmp = TempDir::new().unwrap();
    let fresh = manager(&tmp, &server.url);
    let old = fresh.get_or_create_device_identity().await.unwrap();
    fresh.reset_local_auth_state().await.unwrap();
    fresh
        .authenticate_device("isolated".into(), "fake-password".into(), true)
        .await
        .unwrap();
    let new = fresh.get_or_create_device_identity().await.unwrap();
    let key = fresh.auth_storage.load_device_key().await.unwrap().unwrap();
    assert_ne!(old.id, new.id);
    drop(fresh);
    let restarted = manager(&tmp, &server.url);
    assert_eq!(
        restarted.get_or_create_device_identity().await.unwrap().id,
        new.id
    );
    assert_eq!(
        restarted
            .auth_storage
            .load_device_key()
            .await
            .unwrap()
            .unwrap(),
        key
    );
    restarted
        .apply_stored_auth(reload(&restarted).await)
        .await
        .unwrap();
    assert!(restarted.auth_state.is_authenticated());
    let requests = server.requests.lock().await;
    let login = requests
        .iter()
        .find(|r| r.path == v1::auth::device::LOGIN)
        .unwrap();
    assert_eq!(login.body["device_info"]["device_id"], new.id.to_string());
}

#[tokio::test]
async fn malformed_device_key_nonce_recovers_without_panicking() {
    let tmp = TempDir::new().unwrap();
    let fresh = manager(&tmp, "http://127.0.0.1:9");
    fresh.auth_storage.save_device_key(&[7; 32]).await.unwrap();
    let path = tmp.path().join("device_key.enc");
    let mut envelope: serde_json::Value =
        serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    envelope["nonce"] = json!(BASE64.encode([1, 2, 3]));
    tokio::fs::write(&path, serde_json::to_vec(&envelope).unwrap())
        .await
        .unwrap();
    assert!(
        fresh
            .load_existing_device_signing_key()
            .await
            .unwrap()
            .is_none()
    );
    assert!(!path.exists());
    fresh.ensure_device_signing_key().await.unwrap();
    assert_eq!(
        fresh
            .auth_storage
            .load_device_key()
            .await
            .unwrap()
            .unwrap()
            .len(),
        32
    );
}

#[tokio::test]
async fn disabling_remember_during_refresh_stays_disabled_across_restart() {
    let server = Server::start().await;
    let tmp = TempDir::new().unwrap();
    let fresh = manager(&tmp, &server.url);
    fresh
        .authenticate_device("isolated".into(), "fake-password".into(), true)
        .await
        .unwrap();
    assert!(fresh.auth_storage.cache_path().exists());
    server.pause_refresh.store(true, Ordering::SeqCst);
    let refreshing = {
        let fresh = fresh.clone();
        tokio::spawn(async move { fresh.refresh_access_token().await })
    };
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        server.refresh_started.notified(),
    )
    .await
    .unwrap();
    fresh
        .set_auto_login_scope(false, AutoLoginScope::DeviceOnly)
        .await
        .unwrap();
    server.refresh_release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), refreshing)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    fresh.validate_session().await.unwrap();
    assert!(fresh.auth_state.is_authenticated());
    assert!(!fresh.auth_storage.cache_path().exists());
    drop(fresh);
    let restarted = manager(&tmp, &server.url);
    assert!(
        !restarted
            .auth_storage
            .is_auto_login_enabled(&server.user.id)
            .await
            .unwrap()
    );
    assert!(
        restarted
            .auth_storage
            .load_auth(
                &restarted.device_auth_cache_fingerprint().await.unwrap()
            )
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn stale_password_response_cannot_undo_logout_or_replace_a_newer_login() {
    for replace in [false, true] {
        let server = Server::start().await;
        let tmp = TempDir::new().unwrap();
        let fresh = manager(&tmp, &server.url);
        let pending = {
            let fresh = fresh.clone();
            tokio::spawn(async move {
                fresh
                    .authenticate_device(
                        "paused".into(),
                        "fake-password".into(),
                        true,
                    )
                    .await
            })
        };
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            server.login_started.notified(),
        )
        .await
        .unwrap();
        if replace {
            fresh
                .authenticate_device(
                    "replacement".into(),
                    "fake-password".into(),
                    false,
                )
                .await
                .unwrap();
        } else {
            fresh.logout().await.unwrap();
        }
        let expected_token =
            fresh.api_client.get_token().await.map(|t| t.access_token);
        server.login_release.notify_one();
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(5), pending)
                .await
                .unwrap()
                .unwrap()
                .is_err()
        );
        assert_eq!(
            fresh.api_client.get_token().await.map(|t| t.access_token),
            expected_token
        );
        assert_eq!(fresh.auth_state.is_authenticated(), replace);
        assert!(!fresh.auth_storage.cache_path().exists());
        assert!(
            !fresh
                .auth_storage
                .is_auto_login_enabled(&server.user.id)
                .await
                .unwrap()
        );
    }
}

#[tokio::test]
async fn queued_restore_cannot_start_a_new_session_after_logout() {
    let server = Server::start().await;
    let tmp = TempDir::new().unwrap();
    let fresh = manager(&tmp, &server.url);
    let stored = seed(&fresh, &server).await;
    let refresh_guard = fresh.refresh_lock.lock().await;
    let mut state_changes = fresh.auth_state.subscribe();
    let restoring = {
        let fresh = fresh.clone();
        tokio::spawn(async move { fresh.apply_stored_auth(stored).await })
    };
    // begin_session emits this state change before waiting for refresh ownership.
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        state_changes.changed(),
    )
    .await
    .unwrap()
    .unwrap();
    fresh.logout().await.unwrap();
    drop(refresh_guard);
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(5), restoring)
            .await
            .unwrap()
            .unwrap()
            .is_err()
    );
    assert!(!fresh.auth_state.is_authenticated());
    assert!(fresh.api_client.get_token().await.is_none());
    assert!(!fresh.auth_storage.cache_path().exists());
    assert!(server.requests.lock().await.is_empty());
}

#[tokio::test]
async fn api_callback_refreshes_real_manager_and_its_isolated_storage() {
    let server = Server::start().await;
    let tmp = TempDir::new().unwrap();
    let fresh = manager(&tmp, &server.url);
    fresh
        .authenticate_device("isolated".into(), "fake-password".into(), true)
        .await
        .unwrap();
    server.requests.lock().await.clear();
    server.expired.store(true, Ordering::SeqCst);
    // Exercise the callback installed by with_context, with no explicit callback
    // registration or readiness wait in the test.
    let user: User = fresh.api_client.get(v1::users::CURRENT).await.unwrap();
    assert_eq!(user.id, server.user.id);
    assert_eq!(
        fresh.auth_state.current().token().unwrap().access_token,
        "access-2"
    );
    assert_eq!(reload(&fresh).await.token.refresh_token, "refresh-2");
    let requests = server.requests.lock().await;
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].path, v1::users::CURRENT);
    assert_eq!(requests[0].authorization, vec!["Bearer access-1"]);
    assert_eq!(requests[1].path, v1::auth::REFRESH);
    assert_eq!(requests[1].body["refresh_token"], "refresh-1");
    assert_eq!(requests[2].path, v1::users::CURRENT);
    assert_eq!(requests[2].authorization, vec!["Bearer access-2"]);
}

#[tokio::test]
async fn endpoint_legacy_migration_requires_matching_origin_and_preserves_original_bytes()
 {
    let server = Server::start().await;
    let tmp = TempDir::new().unwrap();
    let legacy_manager = manager(&tmp, &server.url);
    let stored = seed(&legacy_manager, &server).await;
    legacy_manager
        .auth_storage
        .save_device_key(&[7; 32])
        .await
        .unwrap();
    let original = tokio::fs::read(legacy_manager.auth_storage.cache_path())
        .await
        .unwrap();
    for matches in [false, true] {
        let endpoint = if matches {
            server.url.clone()
        } else {
            "http://127.0.0.1:9".into()
        };
        let storage =
            Arc::new(legacy_manager.auth_storage.for_endpoint(&endpoint));
        let mut scoped = AuthManager::with_context(
            ApiClient::new(endpoint),
            storage.clone(),
            tmp.path().join("device.json"),
        );
        scoped.legacy_storage = Some(legacy_manager.auth_storage.clone());
        let loaded = scoped.load_stored_auth().await.unwrap();
        if matches {
            assert_eq!(
                loaded.unwrap().token.access_token,
                stored.token.access_token
            );
            assert!(storage.cache_path().exists());
            assert_eq!(
                storage.load_device_key().await.unwrap().unwrap(),
                vec![7; 32]
            );
            assert!(
                storage
                    .is_auto_login_enabled(&stored.user.id)
                    .await
                    .unwrap()
            );
        } else {
            assert!(loaded.is_none());
            assert!(!storage.cache_path().exists());
            assert!(storage.load_device_key().await.unwrap().is_none());
        }
        assert_eq!(
            tokio::fs::read(legacy_manager.auth_storage.cache_path())
                .await
                .unwrap(),
            original
        );
    }
    assert!(
        server.requests.lock().await.is_empty(),
        "migration does not transmit a credential"
    );
}

#[tokio::test]
async fn login_of_an_older_version_never_comes_back() {
    for end in ["signed out", "expired", "not remembered", "reset"] {
        let server = Server::start().await;
        let tmp = TempDir::new().unwrap();
        let older = manager(&tmp, &server.url);
        seed(&older, &server).await;
        let start = || {
            let scoped = older.auth_storage.for_endpoint(&server.url);
            let mut started = AuthManager::with_context(
                ApiClient::new(server.url.clone()),
                Arc::new(scoped),
                tmp.path().join("device.json"),
            );
            started.legacy_storage = Some(older.auth_storage.clone());
            started
        };
        let first = start();
        let taken_over = first.load_stored_auth().await.unwrap().unwrap();
        first.apply_stored_auth(taken_over).await.unwrap();
        match end {
            "signed out" => first.logout().await.unwrap(),
            "expired" => first.forget_session().await.unwrap(),
            "reset" => first.reset_local_auth_state().await.unwrap(),
            _ => {
                let password = "fake-password".into();
                first
                    .authenticate_device("isolated".into(), password, false)
                    .await
                    .unwrap();
            }
        }
        assert!(older.auth_storage.cache_path().exists());
        let next = start().load_stored_auth().await.unwrap();
        assert!(next.is_none(), "it came back: {end}");
    }
}

/// A renewal works only once. The second attempt has the sign-in that was read
/// at the start, too, although the first one renewed it before it failed.
#[tokio::test]
async fn second_attempt_goes_on_from_the_renewal_of_the_first() {
    let server = Server::start().await;
    let tmp = TempDir::new().unwrap();
    let fresh = manager(&tmp, &server.url);
    let stored = seed(&fresh, &server).await;
    server.expired.store(true, Ordering::SeqCst);
    server.fails.store(true, Ordering::SeqCst);
    assert!(fresh.apply_stored_auth(stored.clone()).await.is_err());
    assert!(!fresh.auth_state.is_authenticated());
    server.fails.store(false, Ordering::SeqCst);
    fresh.apply_stored_auth(stored).await.unwrap();
    assert!(fresh.auth_state.is_authenticated());
    assert_eq!(reload(&fresh).await.token.refresh_token, "refresh-1");
    let requests = server.requests.lock().await;
    let renewals = requests.iter().filter(|r| r.path == v1::auth::REFRESH);
    assert_eq!(renewals.count(), 1);
}

#[tokio::test]
async fn sign_out_before_the_server_answers_ends_the_choice_to_stay() {
    let server = Server::start().await;
    let tmp = TempDir::new().unwrap();
    let fresh = manager(&tmp, &server.url);
    let stored = seed(&fresh, &server).await;
    fresh.logout().await.unwrap();
    assert!(!fresh.auth_storage.cache_path().exists());
    let stays = fresh.auth_storage.is_auto_login_enabled(&stored.user.id);
    assert!(!stays.await.unwrap());
    assert!(server.requests.lock().await.is_empty());
}

#[tokio::test]
async fn catalog_offline_credentials_rotate_without_adopting_another_login() {
    let server = Server::start().await;
    let root = TempDir::new().unwrap();
    let host = manager(&root, &server.url);
    let stored = seed(&host, &server).await;
    let account = stored.user.id;
    let server_id = Uuid::new_v4();
    assert!(host.saved_library(account, None).await.unwrap().is_none());
    assert!(
        host.saved_library(account, Some(server_id))
            .await
            .unwrap()
            .is_none()
    );
    host.apply_stored_auth(stored).await.unwrap();
    let original = reload(&host).await;
    let device = host
        .saved_library(account, Some(server_id))
        .await
        .unwrap()
        .unwrap();
    let installation =
        device.access(|s| Ok(s.installation().to_owned())).unwrap();
    assert_eq!(original.stored_at, reload(&host).await.stored_at);
    assert!(
        host.saved_library(account, Some(Uuid::new_v4()))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        host.saved_library(Uuid::new_v4(), None)
            .await
            .unwrap()
            .is_none()
    );
    drop(device);
    drop(host);

    let restored = manager(&root, &server.url);
    server.expired.store(true, Ordering::SeqCst);
    restored
        .apply_stored_auth(reload(&restored).await)
        .await
        .unwrap();
    let opened = restored
        .saved_library(account, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        opened.access(|s| Ok(s.installation().to_owned())).unwrap(),
        installation
    );
    restored.forget_session().await.unwrap();
    assert!(!opened.current());
    assert!(opened.access(|s| s.entries(0, 1)).is_err());
    assert!(
        restored
            .saved_library(account, None)
            .await
            .unwrap()
            .is_none()
    );
}
