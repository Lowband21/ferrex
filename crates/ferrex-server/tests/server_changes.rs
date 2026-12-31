//! Administrative changes leave a record that outlives everything they touch.
use anyhow::Result;
use axum::{
    Router,
    http::{Method, StatusCode},
};
use axum_test::{TestResponse, TestServer};
use ferrex_console::{
    backup::{self, Backups, Why},
    jobs::{self, Which},
    libraries::{self, Kind, Libraries, Order, Wanted},
};
use ferrex_core::{
    api::{routes::v1, types::server_changes::ServerChangesPage},
    domain::server_changes::{Author, Change, Target},
    types::LibraryId,
};
use ferrex_server::infra::{
    app_state::AppState,
    backup::{Places, missed},
    startup::NoopStartupHooks,
};
use ferrex_settings::wire;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{fs, net::SocketAddr, path::Path, time::Duration};
use tempfile::TempDir;
use uuid::Uuid;

mod common;

struct Fixture {
    server: TestServer,
    state: AppState,
    pool: PgPool,
    _dir: TempDir,
}

/// Somebody who is signed in.
struct Person {
    id: Uuid,
    token: String,
}

#[derive(Debug, sqlx::FromRow)]
struct Recorded {
    actor_id: Option<Uuid>,
    actor_name: Option<String>,
    address: Option<String>,
    device: Option<String>,
    action: String,
    target_id: Option<String>,
    target_name: Option<String>,
    summary: String,
    before: Option<Value>,
    after: Option<Value>,
}

impl Fixture {
    async fn new(pool: PgPool) -> Result<Self> {
        let app =
            common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
                .await?;
        let (router, state, dir) = app.into_parts();
        let router: Router<()> = router.with_state(state.clone());
        let server = TestServer::builder()
            .http_transport()
            .build(router.into_make_service_with_connect_info::<SocketAddr>())
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        Ok(Self {
            server,
            state,
            pool,
            _dir: dir,
        })
    }

    async fn person(&self, name: &str, admin: bool) -> Result<Person> {
        let (id, token) =
            common::create_test_account(&self.server, &self.state, name)
                .await?;
        if admin {
            let rbac = &self.state.unit_of_work().rbac;
            let roles = rbac.get_all_roles().await?;
            let role = roles.iter().find(|role| role.name == "admin").unwrap();
            rbac.assign_user_role(id, role.id, id).await?;
        }
        Ok(Person { id, token })
    }

    async fn send(
        &self,
        person: &Person,
        method: Method,
        path: &str,
        body: Value,
    ) -> TestResponse {
        self.server
            .method(method, path)
            .add_header("authorization", format!("Bearer {}", person.token))
            .add_header("user-agent", "Ferrex test")
            // Nobody trusts a proxy here, so this is only a claim.
            .add_header("x-forwarded-for", "203.0.113.9")
            .json(&body)
            .await
    }

    /// Everything on record, the oldest first.
    async fn recorded(&self) -> Result<Vec<Recorded>> {
        Ok(sqlx::query_as(
            "SELECT actor_id, actor_name, host(address) AS address, device, \
                    action, target_id, target_name, summary, before, after \
             FROM server_changes ORDER BY changed_at, id",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// The same request twice, as an app that lost the first answer does it.
    async fn twice(
        &self,
        person: &Person,
        method: Method,
        path: &str,
        body: Value,
    ) -> TestResponse {
        self.send(person, method.clone(), path, body.clone())
            .await
            .assert_status_success();
        self.send(person, method, path, body).await
    }

    /// What was recorded since there were `count` rows.
    async fn since(&self, count: usize) -> Result<Vec<Recorded>> {
        Ok(self.recorded().await?.split_off(count))
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn account_changes_outlive_the_accounts(pool: PgPool) -> Result<()> {
    let ferrex = Fixture::new(pool).await?;
    let first = ferrex.person("first_admin", true).await?;
    let second = ferrex.person("second_admin", true).await?;
    let start = ferrex.recorded().await?.len();

    let created = ferrex
        .send(
            &first,
            Method::POST,
            v1::admin::USERS,
            json!({"username": "anna", "display_name": "Anna",
                "password": "Created#Secret1"}),
        )
        .await;
    created.assert_status_ok();
    let anna = created.json::<Value>()["data"]["id"].clone();
    let anna = anna.as_str().unwrap();
    let path = v1::admin::USER_ITEM.replace("{id}", anna);
    let edit = json!({"display_name": "Anna B", "is_active": true,
        "new_password": "Changed#Secret2"});
    for _ in 0..2 {
        // The password counts as changed each time, the name does not.
        let edited = ferrex.send(&first, Method::PUT, &path, edit.clone());
        edited.await.assert_status_ok();
    }
    let same = json!({"display_name": "Anna B"});
    let same = ferrex.send(&first, Method::PUT, &path, same).await;
    same.assert_status_ok();
    let off = json!({"is_active": false});
    let off = ferrex.send(&first, Method::PUT, &path, off).await;
    off.assert_status_ok();
    let deleted = ferrex.send(&first, Method::DELETE, &path, json!({})).await;
    deleted.assert_status(StatusCode::NO_CONTENT);

    // The administrator who did all this goes too.
    let path = v1::admin::USER_ITEM.replace("{id}", &first.id.to_string());
    let demoted = json!({"role_ids": []});
    let demoted = ferrex.send(&second, Method::PUT, &path, demoted).await;
    demoted.assert_status_ok();
    let deleted = ferrex.send(&second, Method::DELETE, &path, json!({})).await;
    deleted.assert_status(StatusCode::NO_CONTENT);

    let rows = ferrex.since(start).await?;
    let told = rows.iter().map(|row| (&*row.action, &*row.summary));
    assert_eq!(
        told.collect::<Vec<_>>(),
        [
            ("user.create", "Created the account anna"),
            (
                "user.update",
                "Changed the account anna: display name, new password"
            ),
            ("user.update", "Changed the account anna: new password"),
            ("user.update", "Deactivated the account anna"),
            ("user.delete", "Deleted the account anna"),
            ("user.update", "Changed the account first_admin: roles"),
            ("user.delete", "Deleted the account first_admin"),
        ]
    );
    for row in &rows[..5] {
        assert_eq!(row.actor_id, None, "the account is gone");
        assert_eq!(row.actor_name.as_deref(), Some("first_admin"));
        assert_eq!(row.address.as_deref(), Some("127.0.0.1"));
        assert_eq!(row.device.as_deref(), Some("Ferrex test"));
        assert_eq!(row.target_id.as_deref(), Some(anna));
        assert_eq!(row.target_name.as_deref(), Some("anna"));
    }
    assert_eq!(rows[6].actor_id, Some(second.id));
    assert_eq!(
        rows[1].before,
        Some(json!({"display_name": "Anna", "new_password": false}))
    );
    assert_eq!(
        rows[1].after,
        Some(json!({"display_name": "Anna B", "new_password": true}))
    );
    assert_eq!(rows[4].before.as_ref().unwrap()["roles"], json!(["user"]));
    assert_eq!(
        rows[5].before.as_ref().unwrap()["roles"],
        json!(["admin", "user"])
    );

    // Neither a reset nor anybody with the database at hand removes a row.
    let rows = ferrex.recorded().await?.len();
    let reset = json!({"reset_users": true, "reset_libraries": false,
        "reset_media": false, "confirmation": "RESET_DATABASE"});
    let path = v1::admin::dev::RESET_DATABASE;
    let reset = ferrex.send(&second, Method::POST, path, reset).await;
    reset.assert_status_ok();
    let accounts: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&ferrex.pool)
        .await?;
    assert_eq!(accounts, 0);
    for tampering in [
        "DELETE FROM server_changes",
        "TRUNCATE server_changes",
        "UPDATE server_changes SET actor_name = 'somebody'",
        "UPDATE server_changes SET actor_id = NULL, summary = ''",
    ] {
        let refused = sqlx::query(tampering).execute(&ferrex.pool).await;
        let refused = refused.unwrap_err().to_string();
        assert!(refused.contains("cannot be altered"), "{refused}");
    }
    let kept = ferrex.recorded().await?;
    assert!(kept.len() >= rows, "{kept:?}");
    let everything: String = sqlx::query_scalar(
        "SELECT string_agg(to_jsonb(c)::text, ' ') FROM server_changes c",
    )
    .fetch_one(&ferrex.pool)
    .await?;
    for secret in ["Secret1", "Secret2", "Password#123", "$argon2"] {
        assert!(!everything.contains(secret), "{secret} in {everything}");
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn each_administrative_change_is_recorded_once(
    pool: PgPool,
) -> Result<()> {
    use Method as M;

    let ferrex = Fixture::new(pool).await?;
    let admin = ferrex.person("admin1", true).await?;
    let anna = ferrex.person("anna", false).await?;
    let orchestrator = ferrex.state.scan_control().orchestrator();
    orchestrator.runtime().start_mailbox_runner().await?;
    let start = ferrex.recorded().await?.len();

    let folder = tempfile::tempdir()?;
    let folder = folder.path().canonicalize()?;
    fs::create_dir(folder.join("A film"))?;
    let library = json!({"name": "Films", "library_type": "Movies",
        "paths": [&folder], "watch_for_changes": false, "start_scan": false});
    let library = ferrex
        .send(&admin, M::POST, v1::libraries::COLLECTION, library)
        .await
        .json::<Value>();
    let library = library["data"].as_str().unwrap().to_owned();
    let in_library = |route: &str| route.replace("{id}", &library);
    let edit = json!({"name": "Movies", "auto_scan": false});
    let path = in_library(v1::libraries::ITEM);
    ferrex.twice(&admin, M::PUT, &path, edit).await;

    let command = json!({"correlation_id": Uuid::now_v7()});
    let path = in_library(v1::libraries::scans::START);
    let scan = ferrex.twice(&admin, M::POST, &path, command).await;
    let scan = scan.json::<Value>()["data"]["scan_id"].clone();
    let scan = json!({"scan_id": scan});
    for route in [v1::libraries::scans::PAUSE, v1::libraries::scans::RESUME] {
        let path = in_library(route);
        ferrex.twice(&admin, M::POST, &path, scan.clone()).await;
    }
    let path = in_library(v1::libraries::scans::CANCEL);
    let stopped = ferrex.send(&admin, M::POST, &path, scan.clone()).await;
    stopped.assert_status(StatusCode::ACCEPTED);

    let of_anna = |route: &str| {
        let id = anna.id.to_string();
        route.replace("{id}", &id).replace("{user_id}", &id)
    };
    let access = json!({"expected_revision": 1, "all_libraries": false,
        "library_ids": [&library]});
    let path = of_anna("/api/v1/admin/users/{id}/content-access");
    let access = ferrex.send(&admin, M::PUT, &path, access).await;
    access.assert_status_ok();
    let allow = json!({"user_id": anna.id, "permission": "libraries:scan",
        "granted": true, "reason": "helps out"});
    let path = of_anna(v1::roles::OVERRIDE_PERMISSION);
    ferrex.twice(&admin, M::POST, &path, allow).await;
    let path = of_anna(v1::admin::USER_SESSIONS);
    let sessions = ferrex.send(&admin, M::GET, &path, json!({})).await;
    let session = sessions.json::<Value>()["data"][0]["id"].clone();
    let path = of_anna(v1::admin::REVOKE_SESSION)
        .replace("{session_id}", session.as_str().unwrap());
    ferrex.twice(&admin, M::DELETE, &path, json!({})).await;

    let path = v1::admin::security::SETTINGS;
    let rules = ferrex.send(&admin, M::GET, path, json!({})).await;
    let mut rules = rules.json::<Value>()["data"].clone();
    let days = rules["device_trust_policy"]["trust_duration_days"].clone();
    rules["device_trust_policy"]["trust_duration_days"] = json!(7);
    ferrex.twice(&admin, M::PUT, path, rules).await;
    let limits = json!({"convert": true, "at_once": 2, "largest": "1080p"});
    let path = v1::admin::playback::LIMITS;
    ferrex.twice(&admin, M::PUT, path, limits).await;
    let path = v1::admin::playback::TEST;
    let tested = ferrex.send(&admin, M::POST, path, json!({})).await;
    tested.assert_status_ok();
    let budget = json!({"background_enabled": false,
        "monthly_token_budget": 5, "monthly_request_budget": 1});
    ferrex
        .twice(&admin, M::PUT, v1::discovery::BUDGET, budget)
        .await;

    let again = json!({"operation_id": Uuid::now_v7()});
    let path = in_library(v1::libraries::RESET);
    ferrex.twice(&admin, M::POST, &path, again).await;
    let path = in_library(v1::libraries::ITEM);
    let deleted = ferrex.send(&admin, M::DELETE, &path, json!({})).await;
    deleted.assert_status_ok();
    let reset = json!({"reset_users": false, "reset_libraries": true,
        "reset_media": true, "confirmation": "RESET_DATABASE"});
    let path = v1::admin::dev::RESET_DATABASE;
    let reset = ferrex.send(&admin, M::POST, path, reset).await;
    reset.assert_status_ok();

    let rows = ferrex.since(start).await?;
    let told = rows.iter().map(|row| (&*row.action, &*row.summary));
    assert_eq!(
        told.collect::<Vec<_>>(),
        [
            ("library.create", "Added the library Films"),
            (
                "library.update",
                "Changed the library Movies: auto scan, name"
            ),
            ("scan.start", "Started a scan of Movies"),
            ("scan.pause", "Paused the scan of Movies"),
            ("scan.resume", "Resumed the scan of Movies"),
            ("scan.stop", "Stopped the scan of Movies"),
            (
                "user.library_access",
                "Changed which libraries anna may see"
            ),
            ("user.permission", "Allowed libraries:scan for anna"),
            ("user.end_session", "Ended a session of anna"),
            (
                "settings.update",
                "Changed settings in Signing in: Stay signed in for"
            ),
            (
                "settings.update",
                "Changed settings in Conversion: At the same time, \
                 Largest picture"
            ),
            (
                "server.test_hardware",
                "Tested again what this machine can convert with"
            ),
            (
                "settings.update",
                "Changed the Discovery budget: monthly request budget, \
                 monthly token budget"
            ),
            (
                "library.reset",
                "Erased what was known about the files in Movies"
            ),
            ("scan.start", "Started a scan of Movies"),
            ("library.delete", "Removed the library Movies"),
            ("server.reset", "Erased all libraries, all media"),
        ]
    );
    for row in &rows {
        assert_eq!(row.actor_id, Some(admin.id), "{row:?}");
        assert_eq!(row.actor_name.as_deref(), Some("admin1"));
        assert_eq!(row.address.as_deref(), Some("127.0.0.1"));
    }
    let created = rows[0].after.as_ref().unwrap();
    assert_eq!(created["paths"], json!([&folder]));
    assert_eq!(rows[0].target_id.as_deref(), Some(&*library));
    assert_eq!(rows[0].target_name.as_deref(), Some("Films"));
    assert_eq!(
        (&rows[1].before, &rows[1].after),
        (
            &Some(json!({"name": "Films", "auto_scan": true})),
            &Some(json!({"name": "Movies", "auto_scan": false}))
        )
    );
    assert_eq!(rows[2].after.as_ref().unwrap()["scan_id"], scan["scan_id"]);
    assert_eq!(rows[6].target_name.as_deref(), Some("anna"));
    assert_eq!(
        rows[6].after,
        Some(json!({"all_libraries": false,
            "libraries": ["Movies"]}))
    );
    assert_eq!(
        (&rows[7].before, &rows[7].after),
        (
            &Some(json!({"libraries:scan": null, "reason": null})),
            &Some(json!({"libraries:scan": true, "reason": "helps out"}))
        )
    );
    assert_eq!(rows[8].before.as_ref().unwrap()["session_id"], session);
    assert_eq!(rows[9].target_id.as_deref(), Some("sign_in"));
    assert_eq!(rows[9].before, Some(json!({"sign_in.devices.days": days})));
    assert_eq!(rows[15].before.as_ref().unwrap()["name"], "Movies");
    Ok(())
}

/// Work that failed in a library, and how to name it.
async fn failed_work(pool: &PgPool, library: Uuid) -> Result<Which> {
    sqlx::query(
        "INSERT INTO orchestrator_jobs \
             (id, library_id, kind, payload, priority, state, attempts, \
              dedupe_key, last_error) \
         VALUES ($1, $2, 3, '{}', 1, 'dead_letter', 5, 'metadata:l:/a', \
                 'no answer')",
    )
    .bind(Uuid::now_v7())
    .bind(library)
    .execute(pool)
    .await?;
    Ok(Which {
        kind: "metadata".into(),
        library: library.to_string(),
        reason: "no answer".into(),
    })
}

fn wanted(name: &str, folder: &Path) -> Wanted {
    Wanted {
        name: name.into(),
        kind: Kind::Films,
        folders: vec![folder.display().to_string()],
        on: true,
        watches: false,
        anime: None,
        lookup: None,
        music_lookup: None,
        regular: false,
        every_minutes: 60,
        seen: None,
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn what_the_console_does_is_recorded_once(pool: PgPool) -> Result<()> {
    use Method as M;

    let ferrex = Fixture::new(pool).await?;
    let admin = ferrex.person("admin1", true).await?;
    let orchestrator = ferrex.state.scan_control().orchestrator();
    orchestrator.runtime().start_mailbox_runner().await?;
    let start = ferrex.recorded().await?.len();
    let send = async |method: M, path: &str, body: Value| {
        let answer = ferrex.send(&admin, method, path, body).await;
        answer.assert_status_success();
        answer.json::<Value>()["data"].clone()
    };

    let every = "scanning.watch.every";
    let secret = json!({"changes": [
        {"key": "discovery.key", "value": "or-v1-0123456789"},
    ]});
    let two = json!({"changes": [
        {"key": every, "value": "5m"},
        {"key": "conversion.at_once", "value": 2},
    ]});
    let one = json!({"changes": [
        {"key": "conversion.largest", "value": "720p"},
    ]});
    for change in [&secret, &two, &two] {
        send(M::PUT, wire::SETTINGS, change.clone()).await;
    }
    let store = ferrex.state.settings_store();
    let last = store.history(Some(every))[0].id.to_string();
    let undo = wire::UNDO.replace("{id}", &last);
    send(M::POST, &undo, json!({})).await;
    let by_hand = "[scanning.watch]\nevery = \"7m\"\n";
    fs::write(store.home().join("ferrex.toml"), by_hand)?;
    send(M::PUT, wire::SETTINGS, one).await;

    send(M::POST, backup::BACKUPS, json!({})).await;
    let made = loop {
        let now = send(M::GET, backup::BACKUPS, json!({})).await;
        let mut now: Backups = serde_json::from_value(now)?;
        assert_eq!(now.failed, None);
        match now.list.pop() {
            Some(made) if now.busy.is_none() => break made.name,
            _ => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    };
    let file = backup::BACKUP.replace("{name}", &made);
    let bytes = ferrex.send(&admin, M::GET, &file, json!({})).await;
    let bearer = format!("Bearer {}", admin.token);
    let brought = ferrex
        .server
        .post(backup::UPLOAD)
        .add_header("authorization", bearer)
        .bytes(bytes.into_bytes())
        .await;
    brought.assert_status_ok();
    let all = brought.json::<Value>()["data"].clone();
    let all = serde_json::from_value::<Backups>(all)?.list.into_iter();
    let brought = all.filter(|one| one.why == Why::Uploaded).next_back();
    let brought = brought.unwrap().name;
    send(M::DELETE, &file, json!({})).await;

    // The disk with the last one is gone for a while.
    let folder = store.home().join("backups");
    let away = store.home().join("away");
    fs::rename(&folder, &away)?;
    assert!(missed::look(&Places::of(store), true).is_some());
    for _ in 0..2 {
        send(M::POST, backup::GO_ON, json!({})).await;
        assert_eq!(missed::look(&Places::of(store), true), None);
    }
    fs::write(&folder, "in its place")?;
    let now = send(M::GET, backup::BACKUPS, json!({})).await;
    assert_eq!(now["closed"], "is not a folder");
    fs::remove_file(&folder)?;
    fs::rename(&away, &folder)?;

    let media = tempfile::tempdir()?;
    let media = media.path().canonicalize()?;
    let new = json!(wanted("Films", &media));
    let added = send(M::POST, libraries::LIBRARIES, new).await;
    let added: Libraries = serde_json::from_value(added)?;
    let id = added.all[0].id;
    let of_library = |route: &str| route.replace("{id}", &id.to_string());
    let scan = of_library(libraries::SCAN);
    for order in [
        Order::Start,
        Order::Pause,
        Order::Pause,
        Order::Resume,
        Order::Stop,
        Order::Start,
    ] {
        send(M::POST, &scan, json!(order)).await;
    }
    let renamed = json!(wanted("Cinema", &media));
    for _ in 0..2 {
        let path = of_library(libraries::LIBRARY);
        send(M::PUT, &path, renamed.clone()).await;
    }
    send(M::POST, &of_library(libraries::RESET), json!({})).await;
    for path in [jobs::TRY_AGAIN, jobs::FORGET] {
        let which = json!(failed_work(&ferrex.pool, id).await?);
        send(M::POST, path, which.clone()).await;
        let again = ferrex.send(&admin, M::POST, path, which).await;
        again.assert_status(StatusCode::NOT_FOUND);
    }
    let run = jobs::RUN.replace("{task}", "upkeep");
    send(M::POST, &run, json!({})).await;
    send(M::DELETE, &of_library(libraries::LIBRARY), json!({})).await;
    let restore = backup::RESTORE.replace("{name}", &brought);
    send(M::POST, &restore, json!({})).await;
    assert!(store.home().join("restore-next.json").exists());

    let rows = ferrex.since(start).await?;
    let told = rows.iter().map(|row| (&*row.action, &*row.summary));
    let [downloaded, brought_in, deleted, given_up, restored] = [
        ("Downloaded", &made),
        ("Brought in", &brought),
        ("Deleted", &made),
        ("Went on without", &brought),
        ("Began to restore", &brought),
    ]
    .map(|(words, name)| format!("{words} the backup {name}"));
    assert_eq!(
        told.collect::<Vec<_>>(),
        [
            (
                "settings.update",
                "Changed settings in Discovery: Provider key"
            ),
            (
                "settings.update",
                "Changed settings in Scanning: Time between checks"
            ),
            (
                "settings.update",
                "Changed settings in Conversion: At the same time"
            ),
            (
                "settings.undo",
                "Took back settings in Scanning: Time between checks"
            ),
            (
                "settings.undo",
                "Took back settings in Conversion: At the same time"
            ),
            (
                "settings.update",
                "Edited settings by hand in Scanning: Time between checks"
            ),
            (
                "settings.update",
                "Changed settings in Conversion: Largest picture"
            ),
            ("backup.create", "Started a backup"),
            ("backup.download", &*downloaded),
            ("backup.upload", &*brought_in),
            ("backup.delete", &*deleted),
            ("backup.give_up", &*given_up),
            ("library.create", "Added the library Films"),
            ("scan.start", "Started a scan of Films"),
            ("scan.pause", "Paused the scan of Films"),
            ("scan.resume", "Resumed the scan of Films"),
            ("scan.stop", "Stopped the scan of Films"),
            ("scan.start", "Started a scan of Films"),
            ("library.update", "Changed the library Cinema: name"),
            (
                "library.reset",
                "Erased what was known about the files in Cinema"
            ),
            ("scan.start", "Started a scan of Cinema"),
            (
                "task.retry",
                "Tried failed work again in Cinema: Getting details"
            ),
            (
                "task.forget",
                "Forgot failed work in Cinema: Getting details"
            ),
            ("task.run", "Had the task Upkeep done"),
            ("library.delete", "Removed the library Cinema"),
            ("backup.restore", &*restored),
        ]
    );
    for (n, row) in rows.iter().enumerate() {
        let who = if n == 5 { None } else { Some("admin1") };
        assert_eq!(row.actor_name.as_deref(), who, "{row:?}");
    }
    let values = |row: &Recorded| (row.before.clone(), row.after.clone());
    let both = |before, after| (Some(before), Some(after));
    assert_eq!(
        values(&rows[0]),
        both(
            json!({"discovery.key": null}),
            json!({"discovery.key": "(hidden)"})
        )
    );
    assert_eq!(
        values(&rows[3]),
        both(json!({every: "5m"}), json!({every: "30s"}))
    );
    assert_eq!(rows[3].target_id.as_deref(), Some("scanning"));
    assert_eq!(rows[8].target_id.as_deref(), Some(&*made));
    Ok(())
}

/// Nothing is changed that cannot be recorded.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_change_that_cannot_be_recorded_is_not_made(
    pool: PgPool,
) -> Result<()> {
    use Method as M;

    let ferrex = Fixture::new(pool).await?;
    let admin = ferrex.person("admin1", true).await?;
    let anna = ferrex.person("anna", false).await?;
    let library = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO libraries (id, name, library_type, paths) \
         VALUES ($1, 'Films', 'movies', ARRAY['/nowhere'])",
    )
    .bind(library)
    .execute(&ferrex.pool)
    .await?;
    let which = failed_work(&ferrex.pool, library).await?;
    let state = "SELECT jsonb_build_array(
        (SELECT jsonb_agg(l) FROM libraries l),
        (SELECT jsonb_agg(p) FROM account_content_policies p),
        (SELECT jsonb_agg(p) FROM user_permissions p),
        (SELECT jsonb_agg(s.revoked ORDER BY s.id) FROM auth_sessions s),
        (SELECT jsonb_agg(b) FROM semantic_discovery_budget b),
        (SELECT jsonb_agg(j) FROM orchestrator_jobs j)
    )";
    let store = ferrex.state.settings_store();
    let backups = ferrex.state.backups();
    let chosen = &ferrex.state.config().auth;
    backups
        .make(ferrex.pool.clone(), store, chosen, Why::Asked)
        .await?;
    let mut made = backups.view(store);
    let file = backup::BACKUP.replace("{name}", &made.list[0].name);
    let restore = backup::RESTORE.replace("{name}", &made.list[0].name);
    let set = store.settings().set().clone();
    let media = tempfile::tempdir()?;
    let media = media.path().canonicalize()?;
    let path = v1::admin::security::SETTINGS;
    let rules = ferrex.send(&admin, M::GET, path, json!({})).await;
    let mut rules = rules.json::<Value>()["data"].clone();
    rules["device_trust_policy"]["trust_duration_days"] = json!(7);
    let before: Value =
        sqlx::query_scalar(state).fetch_one(&ferrex.pool).await?;
    sqlx::raw_sql(
        "CREATE FUNCTION no_room() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN RAISE EXCEPTION 'the disk is full'; END $$; \
         CREATE TRIGGER no_room BEFORE INSERT ON server_changes \
         FOR EACH ROW EXECUTE FUNCTION no_room();",
    )
    .execute(&ferrex.pool)
    .await?;

    let session = ferrex.state.auth_service();
    let session = session.list_sessions_for_user(anna.id).await?[0].id;
    let account = format!("/api/v1/admin/users/{}", anna.id);
    let library = v1::libraries::ITEM.replace("{id}", &library.to_string());
    let permission =
        v1::roles::OVERRIDE_PERMISSION.replace("{id}", &anna.id.to_string());
    let reset = json!({"reset_users": true, "reset_libraries": true,
        "reset_media": true, "confirmation": "RESET_DATABASE"});
    for (method, path, body) in [
        (M::PUT, library.clone(), json!({"name": "Movies"})),
        (M::DELETE, library, json!({})),
        (
            M::PUT,
            format!("{account}/content-access"),
            json!({"expected_revision": 1, "all_libraries": false,
                "library_ids": []}),
        ),
        (
            M::POST,
            permission,
            json!({"user_id": anna.id, "permission": "libraries:scan",
                "granted": true, "reason": null}),
        ),
        (
            M::DELETE,
            format!("{account}/sessions/{session}"),
            json!({}),
        ),
        (M::PUT, v1::admin::security::SETTINGS.into(), rules),
        (
            M::PUT,
            v1::admin::playback::LIMITS.into(),
            json!({"convert": false}),
        ),
        (
            M::PUT,
            v1::discovery::BUDGET.into(),
            json!({"background_enabled": false, "monthly_token_budget": 5,
                "monthly_request_budget": 1}),
        ),
        (M::POST, v1::admin::dev::RESET_DATABASE.into(), reset),
        (
            M::PUT,
            wire::SETTINGS.into(),
            json!({"changes": [
                {"key": "scanning.watch.every", "value": "5m"},
            ]}),
        ),
        (M::POST, backup::BACKUPS.into(), json!({})),
        (M::GET, file.clone(), json!({})),
        (M::DELETE, file, json!({})),
        (M::POST, restore, json!({})),
        (
            M::POST,
            libraries::LIBRARIES.into(),
            json!(wanted("Series", &media)),
        ),
        (M::POST, jobs::FORGET.into(), json!(which)),
        (M::POST, jobs::RUN.replace("{task}", "upkeep"), json!({})),
    ] {
        let answer = ferrex.send(&admin, method.clone(), &path, body).await;
        // Libraries answer 200 with an error in the body.
        let failed = answer.status_code().is_server_error()
            || answer.json::<Value>()["error"].is_string();
        assert!(failed, "{method} {path}: {}", answer.text());
        let after: Value =
            sqlx::query_scalar(state).fetch_one(&ferrex.pool).await?;
        assert_eq!(after, before, "{method} {path}");
        assert_eq!(*store.settings().set(), set, "{method} {path}");
        if path == v1::admin::dev::RESET_DATABASE {
            // It has made its backup before it finds out.
            made = backups.view(store);
        }
        assert_eq!(backups.view(store), made, "{method} {path}");
        let next = store.home().join("restore-next.json");
        assert!(!next.exists(), "{method} {path}");
    }
    Ok(())
}

fn user_change(action: &'static str, id: Uuid) -> Change {
    Change::new(action, Target::user(id, "somebody"), "Did something")
}

fn page(answer: TestResponse) -> ServerChangesPage {
    answer.assert_status_ok();
    serde_json::from_value(answer.json::<Value>()["data"].clone()).unwrap()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn the_record_is_read_in_pages_and_by_filter(pool: PgPool) -> Result<()> {
    let ferrex = Fixture::new(pool).await?;
    let admin = ferrex.person("admin1", true).await?;
    let gone = ferrex.person("gone", false).await?;
    let read = async |filter: &str| {
        let path = format!("{}?{filter}", v1::admin::CHANGES);
        ferrex.send(&admin, Method::GET, &path, json!({})).await
    };
    let [first, second] = [1, 2].map(Uuid::from_u128);
    // The time of a transaction, so all of these happened at the same time.
    sqlx::query(
        "ALTER TABLE server_changes ALTER changed_at SET DEFAULT now()",
    )
    .execute(&ferrex.pool)
    .await?;
    let author = Author::default().with_account(Some(gone.id));
    let mut step = ferrex.pool.begin().await?;
    for change in [
        user_change("test.first", first),
        user_change("test.first", second),
        user_change("test.second", first),
        user_change("test.third", second),
        user_change("testing.first", second),
    ] {
        author.record(&mut *step, change).await?;
    }
    step.commit().await?;

    let mut seen = Vec::new();
    let mut cursor = String::new();
    for size in [2, 2, 1] {
        let part = page(read(&format!("action=test&limit=2{cursor}")).await);
        assert_eq!(part.changes.len(), size);
        seen.extend(part.changes.into_iter().map(|change| change.id));
        match part.next_cursor {
            Some(next) => cursor = format!("&cursor={next}"),
            None => assert_eq!(size, 1, "only the last page is the end"),
        }
    }
    let all = page(read("action=test").await).changes;
    let all = all.iter().map(|change| change.id).collect::<Vec<_>>();
    assert_eq!(seen, all);
    assert!(all.is_sorted_by(|one, other| one > other), "{all:?}");
    let damaged = read("cursor=12").await;
    damaged.assert_status(StatusCode::BAD_REQUEST);

    let everything = page(read("").await).changes.len();
    let now =
        chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
    for (filter, expected) in [
        ("action=test.".into(), 4),
        ("action=test.first".into(), 2),
        (format!("action=test&person={}", gone.id), 5),
        ("action=test&person=GONE".into(), 5),
        ("action=test&person=admin1".into(), 0),
        (format!("action=test&target_kind=user&target_id={first}"), 2),
        ("action=test&target_kind=library".into(), 0),
        (format!("since={now}"), 0),
        (format!("until={now}"), everything),
    ] {
        let found = page(read(&filter).await).changes.len();
        assert_eq!(found, expected, "{filter}");
    }

    // The account goes, and its name still finds what it did.
    let path = v1::admin::USER_ITEM.replace("{id}", &gone.id.to_string());
    let deleted = ferrex.send(&admin, Method::DELETE, &path, json!({})).await;
    deleted.assert_status(StatusCode::NO_CONTENT);
    let found = page(read("action=test&person=gone").await).changes;
    assert_eq!(found.len(), 5);
    let actor = found[0].actor.as_ref().unwrap();
    assert_eq!((actor.id, &*actor.name), (None, "gone"));
    let newest = &page(read("limit=1").await).changes[0];
    assert_eq!(newest.action, "user.delete");
    assert_eq!(newest.actor.as_ref().unwrap().id, Some(admin.id));
    assert_eq!(newest.address.as_deref(), Some("127.0.0.1"));
    assert_eq!(newest.device.as_deref(), Some("Ferrex test"));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn the_record_does_not_name_libraries_the_reader_may_not_see(
    pool: PgPool,
) -> Result<()> {
    let ferrex = Fixture::new(pool).await?;
    let everywhere = ferrex.person("everywhere", true).await?;
    let restricted = ferrex.person("restricted", true).await?;
    let owner = ferrex.person("owner", false).await?;
    let ids = [1, 2, 3, 4, 5].map(Uuid::from_u128);
    let names = ["Seen", "Unseen", "Secret", "Former", "FormerSecret"];
    for (id, name) in ids.iter().zip(names) {
        let secret = name.ends_with("Secret").then_some(owner.id);
        let family = secret.map_or("movies", |_| "personal_videos");
        sqlx::query(
            "INSERT INTO libraries \
             (id, name, library_type, paths, private_owner_id) \
             VALUES ($1, $2, $3, ARRAY['/media/' || $2], $4)",
        )
        .bind(id)
        .bind(name)
        .bind(family)
        .bind(secret)
        .execute(&ferrex.pool)
        .await?;
        let id = LibraryId(*id);
        let summary = format!("Added the library {name}");
        let change =
            Change::new("library.create", Target::library(id, name), summary)
                .after(json!({"paths": [format!("/media/{name}")]}));
        Author::default().record(&ferrex.pool, change).await?;
    }
    let both = json!({"libraries": [{"name": "Seen"}, {"name": "Unseen"}]});
    let change = user_change("user.library_access", owner.id)
        .after(both)
        .naming([LibraryId(ids[0]), LibraryId(ids[1])]);
    Author::default().record(&ferrex.pool, change).await?;
    sqlx::query("DELETE FROM libraries WHERE id = ANY($1)")
        .bind(&ids[3..])
        .execute(&ferrex.pool)
        .await?;
    sqlx::query(
        "UPDATE account_content_policies SET all_libraries = false \
         WHERE account_id = $1",
    )
    .bind(restricted.id)
    .execute(&ferrex.pool)
    .await?;
    sqlx::query(
        "INSERT INTO account_library_grants (account_id, library_id) \
         VALUES ($1, $2)",
    )
    .bind(restricted.id)
    .bind(ids[0])
    .execute(&ferrex.pool)
    .await?;

    let path = format!("{}?action=library.", v1::admin::CHANGES);
    for (person, visible) in [
        (&everywhere, &["Seen", "Unseen", "Former"][..]),
        (&restricted, &["Seen"][..]),
    ] {
        let answer = ferrex.send(person, Method::GET, &path, json!({})).await;
        let text = answer.text();
        let changes = page(answer).changes;
        assert_eq!(changes.len(), names.len(), "a hidden change still counts");
        for (change, name) in changes.iter().rev().zip(names) {
            let seen = visible.contains(&name);
            assert_eq!(change.withheld, !seen, "{name}");
            assert_eq!(change.target.name.as_deref(), seen.then_some(name));
            assert_eq!(change.target.id.is_some(), seen, "{name}");
            assert_eq!(change.after.is_some(), seen, "{name}");
            let quoted = format!("the library {name}\"");
            assert_eq!(text.contains(&quoted), seen, "{name} in {text}");
        }
    }

    // About somebody, but naming a library: the person may be known.
    let path = format!("{}?action=user.library_access", v1::admin::CHANGES);
    let answer = ferrex
        .send(&restricted, Method::GET, &path, json!({}))
        .await;
    let change = &page(answer).changes[0];
    assert!(change.withheld && change.after.is_none());
    assert_eq!(change.summary, "Did something");
    assert_eq!(change.target.name.as_deref(), Some("somebody"));
    Ok(())
}
