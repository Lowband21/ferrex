//! Every administrative route asks for its own permission, and restricted
//! library access hides libraries without getting in the way.
use anyhow::Result;
use axum::{
    Router,
    http::{Method, StatusCode},
};
use axum_test::{TestResponse, TestServer};
use ferrex_console::{
    backup, browser, day, health, jobs, libraries, log, machine, people,
    review, rights, viewing,
};
use ferrex_core::{api::routes::v1, types::LibraryId};
use ferrex_server::infra::{
    app_state::AppState, config::store::Author, needs,
    startup::NoopStartupHooks,
};
use ferrex_settings::{change::Change, wire as settings};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{net::SocketAddr, path::PathBuf};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

mod common;

struct Fixture {
    server: TestServer,
    state: AppState,
    pool: PgPool,
    _dir: TempDir,
}

/// Somebody who is signed in, with single permissions besides their role.
struct Person {
    name: &'static str,
    id: Uuid,
    token: String,
    permissions: &'static [&'static str],
}

const ACCOUNTS: &[&str] = &[
    "users:read",
    "users:create",
    "users:update",
    "users:delete",
    "users:manage_roles",
];

impl Fixture {
    async fn new(pool: PgPool, root: Option<PathBuf>) -> Result<Self> {
        let hooks = &NoopStartupHooks;
        let app = match root {
            Some(root) => {
                common::build_test_app_with_media_root(
                    pool.clone(),
                    hooks,
                    root,
                )
                .await?
            }
            None => {
                common::build_test_app_with_hooks(pool.clone(), hooks).await?
            }
        };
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

    async fn person(
        &self,
        name: &'static str,
        permissions: &'static [&'static str],
    ) -> Result<Person> {
        let (id, token) =
            common::create_test_account(&self.server, &self.state, name)
                .await?;
        let rbac = &self.state.unit_of_work().rbac;
        for permission in permissions {
            rbac.override_user_permission(id, permission, true, id, None)
                .await?;
        }
        Ok(Person {
            name,
            id,
            token,
            permissions,
        })
    }

    async fn admin(&self, name: &'static str) -> Result<Person> {
        let person = self.person(name, &[]).await?;
        let role = self.role("admin").await?;
        let rbac = &self.state.unit_of_work().rbac;
        rbac.assign_user_role(person.id, role, person.id).await?;
        Ok(person)
    }

    async fn role(&self, name: &str) -> Result<Uuid> {
        let roles = self.state.unit_of_work().rbac.get_all_roles().await?;
        Ok(roles.iter().find(|role| role.name == name).unwrap().id)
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
            .json(&body)
            .await
    }

    async fn get(&self, person: &Person, path: &str) -> TestResponse {
        self.send(person, Method::GET, path, json!({})).await
    }

    /// Leaves somebody only one library to see.
    async fn restrict(&self, person: &Person, to: LibraryId) -> Result<()> {
        sqlx::query(
            "WITH policy AS ( \
                 UPDATE account_content_policies SET all_libraries = false \
                 WHERE account_id = $1 \
             ) \
             INSERT INTO account_library_grants (account_id, library_id) \
             VALUES ($1, $2)",
        )
        .bind(person.id)
        .bind(to.0)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn each_administrative_route_asks_for_its_own_permission(
    pool: PgPool,
) -> Result<()> {
    use Method as M;

    let ferrex = Fixture::new(pool, None).await?;
    let admin = ferrex.admin("admin1").await?;
    let people = [
        ferrex.person("nobody", &[]).await?,
        ferrex.person("accounts", ACCOUNTS).await?,
        ferrex.person("reader", &["server:read_settings"]).await?,
        ferrex.person("writer", &["server:update_settings"]).await?,
        ferrex.person("logs", &["server:read_logs"]).await?,
        ferrex.person("tasks", &["server:manage_tasks"]).await?,
        ferrex.person("adds", &["libraries:create"]).await?,
        ferrex.person("edits", &["libraries:update"]).await?,
        ferrex.person("removes", &["libraries:delete"]).await?,
        ferrex.person("scans", &["libraries:scan"]).await?,
        ferrex.person("resets", &["server:reset_database"]).await?,
    ];
    // A browser is told the same, to offer nothing that is refused below.
    let told = async |person: &Person| {
        let told = ferrex.get(person, browser::SESSION).await;
        let told = told.json::<Value>()["data"].clone();
        serde_json::from_value::<browser::Person>(told).map(|one| one.access)
    };
    assert!(told(&admin).await?.is_administrator());
    let everybody = told(&people[0]).await?;
    for person in &people {
        let access = told(person).await?;
        assert!(!access.is_administrator(), "{}", person.name);
        let mut own = rights::all();
        own.retain(|one| access.has(&one.name) && !everybody.has(&one.name));
        let own: Vec<_> = own.iter().map(|one| one.name.as_str()).collect();
        assert_eq!(own, person.permissions, "{}", person.name);
    }

    let id = Uuid::now_v7().to_string();
    let of = |route: &str| {
        let names = ["{id}", "{user_id}", "{session_id}", "{device}"];
        let names = names.iter().chain(&[
            "{name}",
            "{task}",
            "{file_id}",
            "{library_id}",
        ]);
        names.fold(route.to_owned(), |route, name| route.replace(name, &id))
    };
    // Whoever looks again gets an answer from here.
    let stop = CancellationToken::new();
    tokio::spawn(needs::watch(ferrex.state.clone(), stop.clone()));
    // A backup that somebody may start has no place to go.
    let nowhere = [Change {
        key: "backup.folder".into(),
        value: Some("/proc/nowhere".into()),
    }];
    let by = Author {
        id: None,
        name: "The test".into(),
    };
    let store = ferrex.state.settings_store();
    store.change(None, &nowhere, &by)?;

    const SETTINGS: &[&str] = &["server:read_settings"];
    const CHANGE: &[&str] = &["server:update_settings"];
    const TASKS: &[&str] = &["server:manage_tasks"];
    const WORK: &[&str] = &["server:read_settings", "server:manage_tasks"];
    const LOGS: &[&str] = &["server:read_logs"];
    const LIBRARIES: &[&str] = &[
        "libraries:create",
        "libraries:update",
        "libraries:delete",
        "libraries:scan",
    ];
    const TITLES: &[&str] = &["libraries:scan", "libraries:update"];
    let picture = review::ART.replace("{size}", "none");
    // Nothing that is sent here does anything: the bodies are empty and the
    // ids unknown. Whoever may use a route gets another answer than 403.
    let routes: Vec<(M, String, &[&str])> = vec![
        (M::GET, v1::admin::USERS.into(), &["users:read"]),
        (M::POST, v1::admin::USERS.into(), &["users:create"]),
        (M::PUT, of(v1::admin::USER_ITEM), &["users:update"]),
        (M::DELETE, of(v1::admin::USER_ITEM), &["users:delete"]),
        (M::PUT, of(v1::admin::USER_ROLES), &["users:manage_roles"]),
        (M::GET, of(v1::admin::USER_SESSIONS), &["users:read"]),
        (M::DELETE, of(v1::admin::REVOKE_SESSION), &["users:update"]),
        (M::GET, of(v1::admin::USER_CONTENT_ACCESS), &["users:read"]),
        (
            M::PUT,
            of(v1::admin::USER_CONTENT_ACCESS),
            &["users:manage_roles"],
        ),
        (M::GET, v1::users::COLLECTION.into(), &["users:read"]),
        (M::GET, v1::roles::LIST.into(), &["users:manage_roles"]),
        (M::GET, v1::admin::STATS.into(), &["server:read_settings"]),
        (
            M::GET,
            v1::admin::playback::ACTIVITY.into(),
            &["server:read_settings"],
        ),
        (
            M::GET,
            v1::admin::playback::DEVICES.into(),
            &["server:read_settings"],
        ),
        (
            M::GET,
            of(v1::admin::playback::COVERAGE),
            &["server:read_settings"],
        ),
        (
            M::PUT,
            v1::admin::playback::LIMITS.into(),
            &["server:update_settings"],
        ),
        (
            M::POST,
            v1::admin::playback::TEST.into(),
            &["server:manage_tasks"],
        ),
        (
            M::GET,
            v1::admin::security::SETTINGS.into(),
            &["server:read_settings"],
        ),
        (
            M::PUT,
            v1::admin::security::SETTINGS.into(),
            &["server:update_settings"],
        ),
        (
            M::GET,
            v1::discovery::MODEL.into(),
            &["server:read_settings"],
        ),
        (
            M::PUT,
            v1::discovery::MODEL.into(),
            &["server:update_settings"],
        ),
        (
            M::GET,
            v1::discovery::BUDGET.into(),
            &["server:read_settings"],
        ),
        (
            M::PUT,
            v1::discovery::BUDGET.into(),
            &["server:update_settings"],
        ),
        (M::GET, v1::admin::CHANGES.into(), &["server:read_logs"]),
        (
            M::GET,
            v1::admin::MEDIA_ROOT_BROWSER.into(),
            &["libraries:create", "libraries:update"],
        ),
        (
            M::GET,
            v1::admin::dev::RESET_CHECK.into(),
            &["server:reset_database"],
        ),
        (
            M::POST,
            v1::admin::dev::RESET_DATABASE.into(),
            &["server:reset_database"],
        ),
        (M::GET, v1::scan::ACTIVE.into(), &["libraries:scan"]),
        (M::GET, v1::scan::HISTORY.into(), &["libraries:scan"]),
        (M::GET, v1::scan::METRICS.into(), &["libraries:scan"]),
        (M::GET, v1::scan::CONFIG.into(), &["libraries:scan"]),
        (M::GET, settings::SETTINGS.into(), SETTINGS),
        (M::GET, settings::HISTORY.into(), SETTINGS),
        (M::POST, settings::CHECK.into(), SETTINGS),
        (M::PUT, settings::SETTINGS.into(), CHANGE),
        (M::POST, of(settings::UNDO), CHANGE),
        (M::GET, health::HEALTH.into(), WORK),
        (M::POST, health::LOOK_AGAIN.into(), TASKS),
        (M::GET, machine::MACHINE.into(), SETTINGS),
        (M::GET, jobs::JOBS.into(), WORK),
        (M::POST, jobs::TRY_AGAIN.into(), TASKS),
        (M::POST, jobs::FORGET.into(), TASKS),
        (M::POST, of(jobs::RUN), TASKS),
        (M::GET, day::DAY.into(), WORK),
        (M::GET, viewing::HISTORY.into(), SETTINGS),
        (M::GET, viewing::STATISTICS.into(), SETTINGS),
        (M::POST, v1::admin::playback::STOP.into(), TASKS),
        (M::GET, log::LOG.into(), LOGS),
        (M::GET, log::REPORT.into(), LOGS),
        (M::GET, people::PEOPLE.into(), ACCOUNTS),
        (M::POST, people::PEOPLE.into(), &["users:create"]),
        (
            M::PUT,
            of(people::PERSON),
            &["users:update", "users:manage_roles"],
        ),
        (M::DELETE, of(people::PERSON), &["users:delete"]),
        (M::POST, of(people::SIGN_OUT), &["users:update"]),
        (M::DELETE, of(people::DEVICE), &["users:update"]),
        (M::GET, libraries::LIBRARIES.into(), LIBRARIES),
        (M::POST, libraries::LIBRARIES.into(), &["libraries:create"]),
        (M::PUT, of(libraries::LIBRARY), &["libraries:update"]),
        (M::DELETE, of(libraries::LIBRARY), &["libraries:delete"]),
        (M::POST, of(libraries::RESET), &["libraries:delete"]),
        (M::POST, of(libraries::SCAN), &["libraries:scan"]),
        (
            M::GET,
            libraries::FOLDERS.into(),
            &["libraries:create", "libraries:update"],
        ),
        (
            M::GET,
            of(v1::admin::playback_markers::LIBRARY),
            &["libraries:update"],
        ),
        (
            M::POST,
            of(v1::admin::playback_markers::LIBRARY),
            &["libraries:update"],
        ),
        (
            M::GET,
            of(v1::admin::playback_markers::FILE),
            &["libraries:update"],
        ),
        (
            M::POST,
            of(v1::admin::playback_markers::FILE),
            &["libraries:update"],
        ),
        (
            M::POST,
            of(v1::admin::playback_markers::EDGE),
            &["libraries:update"],
        ),
        (M::GET, review::REVIEW.into(), TITLES),
        (M::GET, of(review::CASE), TITLES),
        (M::GET, of(review::SEARCH), TITLES),
        (M::GET, of(review::EFFECT), TITLES),
        (M::GET, of(&picture), TITLES),
        (M::POST, review::DECIDE.into(), &["libraries:update"]),
        (
            M::GET,
            backup::BACKUPS.into(),
            &[
                "server:read_settings",
                "server:manage_tasks",
                "server:reset_database",
            ],
        ),
        (M::POST, backup::BACKUPS.into(), TASKS),
        // A backup holds everything, whatever permissions somebody collects.
        (M::GET, of(backup::BACKUP), &[]),
        (M::DELETE, of(backup::BACKUP), &[]),
        (M::POST, of(backup::RESTORE), &[]),
        (M::POST, backup::UPLOAD.into(), &[]),
        (M::POST, backup::GO_ON.into(), &[]),
        // Left to the admin role as well.
        (M::GET, "/api/v1/lab/snapshots".into(), &[]),
        (M::POST, v1::admin::sessions::REGISTER.into(), &[]),
        (
            M::GET,
            format!("{}?mode=admin", v1::collections::COLLECTION),
            &[],
        ),
    ];
    for (method, path, needs) in routes {
        let send = async |person: &Person| {
            let answer = ferrex.send(person, method.clone(), &path, json!({}));
            answer.await.status_code()
        };
        let status = send(&admin).await;
        assert_ne!(status, StatusCode::FORBIDDEN, "admin: {method} {path}");
        for person in &people {
            let allowed =
                needs.iter().any(|one| person.permissions.contains(one));
            let status = send(person).await;
            assert_eq!(
                status != StatusCode::FORBIDDEN,
                allowed,
                "{} got {status} for {method} {path}",
                person.name
            );
        }
    }

    stop.cancel();

    // The answer to a change does not tell those who may only write.
    let limits = json!({"convert": true});
    let path = v1::admin::playback::LIMITS;
    let told = ferrex.send(&people[3], M::PUT, path, limits).await;
    told.assert_status_ok();
    assert_eq!(told.json::<Value>()["data"]["watching"], json!([]));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn managing_accounts_is_no_way_to_become_an_administrator(
    pool: PgPool,
) -> Result<()> {
    use Method as M;

    let ferrex = Fixture::new(pool, None).await?;
    let admin = ferrex.admin("admin1").await?;
    let manager = ferrex.person("manager", ACCOUNTS).await?;
    let anna = ferrex.person("anna", &[]).await?;
    let (all, usual) =
        (ferrex.role("admin").await?, ferrex.role("user").await?);
    let roles = |person: &Person| {
        v1::roles::USER_ROLES.replace("{id}", &person.id.to_string())
    };
    let account = |person: &Person| {
        v1::admin::USER_ITEM.replace("{id}", &person.id.to_string())
    };
    let overriding = |person: &Person, permission: &str, granted: bool| {
        let id = person.id.to_string();
        let path = v1::roles::OVERRIDE_PERMISSION.replace("{id}", &id);
        let body = json!({"user_id": person.id, "permission": permission,
            "granted": granted, "reason": null});
        (M::POST, path, body)
    };
    let newcomer = json!({"username": "newcomer", "display_name": "New",
        "password": "Password#123", "role_ids": [all]});
    for (method, path, body) in [
        (M::PUT, roles(&manager), json!([usual, all])),
        (M::PUT, roles(&anna), json!([all])),
        (M::PUT, roles(&admin), json!([usual])),
        (M::PUT, account(&manager), json!({"role_ids": [all]})),
        (M::POST, v1::admin::USERS.into(), newcomer.clone()),
        (M::POST, v1::users::COLLECTION.into(), newcomer),
        (M::PUT, account(&admin), json!({"display_name": "The boss"})),
        overriding(&manager, "server:update_settings", true),
        overriding(&anna, "libraries:delete", true),
    ] {
        let answer = ferrex.send(&manager, method, &path, body).await;
        let text = answer.text();
        assert_eq!(answer.status_code(), StatusCode::FORBIDDEN, "{path}");
        assert!(text.contains("administrator") || text.contains("yourself"));
    }

    // What an account manager is there for. Apps send the roles along even
    // where they stay the same.
    let renamed = json!({"display_name": "Anna", "role_ids": [usual]});
    for (method, path, body) in [
        (M::PUT, account(&anna), renamed),
        (M::PUT, roles(&anna), json!([])),
        (M::PUT, roles(&anna), json!([usual])),
        overriding(&anna, "users:read", true),
        overriding(&anna, "libraries:delete", false),
    ] {
        let answer = ferrex.send(&manager, method, &path, body).await;
        answer.assert_status_ok();
    }
    let made = json!({"role_ids": [usual, all]});
    let made = ferrex.send(&admin, M::PUT, &account(&anna), made).await;
    made.assert_status_ok();
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn restricted_library_access_does_not_block_administration(
    pool: PgPool,
) -> Result<()> {
    let media = tempfile::tempdir()?;
    let root = media.path().canonicalize()?;
    for folder in ["films/Seen film", "family/Secret trip", "new"] {
        std::fs::create_dir_all(root.join(folder))?;
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("family"), root.join("link"))?;
    let ferrex = Fixture::new(pool, Some(root.clone())).await?;
    let admin = ferrex.admin("admin1").await?;
    let restricted = ferrex.admin("restricted").await?;
    let (mut libraries, mut scans) = (Vec::new(), Vec::new());
    let orchestrator = ferrex.state.scan_control().orchestrator();
    orchestrator.runtime().start_mailbox_runner().await?;
    for (name, folder) in [("Films", "films"), ("Family", "family")] {
        let library = json!({"name": name, "library_type": "Movies",
            "paths": [root.join(folder)], "watch_for_changes": false,
            "start_scan": false});
        let path = v1::libraries::COLLECTION;
        let library = ferrex.send(&admin, Method::POST, path, library).await;
        let library = library.json::<Value>()["data"].clone();
        let library: Uuid = serde_json::from_value(library)?;
        let path =
            v1::libraries::scans::START.replace("{id}", &library.to_string());
        let command = json!({"correlation_id": Uuid::now_v7()});
        let scan = ferrex.send(&admin, Method::POST, &path, command).await;
        scan.assert_status(StatusCode::ACCEPTED);
        let scan = scan.json::<Value>()["data"]["scan_id"].clone();
        scans.push(serde_json::from_value::<Uuid>(scan)?);
        libraries.push(LibraryId(library));
    }
    let films = libraries[0];
    ferrex.restrict(&restricted, films).await?;

    for (person, visible) in [(&admin, 2), (&restricted, 1)] {
        let active = ferrex.get(person, v1::scan::ACTIVE).await;
        active.assert_status_ok();
        let active = active.json::<Value>()["data"].clone();
        assert_eq!(active["count"], json!(visible), "{}", person.name);
        let listed = active["scans"].as_array().unwrap().iter();
        assert!(listed.clone().any(|one| one["library_id"] == json!(films)));
        assert_eq!(listed.count(), visible);
        for (scan, seen) in scans.iter().zip([true, visible == 2]) {
            let events = v1::scan::EVENTS.replace("{id}", &scan.to_string());
            let latest = format!("{}?scan_id={scan}", v1::scan::PROGRESS);
            for path in [events, latest] {
                let status = ferrex.get(person, &path).await.status_code();
                let expected = match seen {
                    true => StatusCode::OK,
                    false => StatusCode::NOT_FOUND,
                };
                assert_eq!(status, expected, "{} {path}", person.name);
            }
        }
    }

    for path in [
        v1::scan::HISTORY,
        v1::scan::METRICS,
        v1::scan::CONFIG,
        v1::admin::STATS,
        v1::admin::playback::DEVICES,
        v1::admin::dev::RESET_CHECK,
    ] {
        ferrex.get(&restricted, path).await.assert_status_ok();
    }

    let browse = async |person: &Person, folder: &str| {
        let path = format!("{}?path={folder}", v1::admin::MEDIA_ROOT_BROWSER);
        ferrex.get(person, &path).await
    };
    let names = |answer: TestResponse| {
        answer.assert_status_ok();
        let entries = answer.json::<Value>()["data"]["entries"].clone();
        let entries = entries.as_array().unwrap().iter();
        let names = entries.map(|entry| entry["name"].as_str().unwrap());
        names.map(str::to_owned).collect::<Vec<_>>()
    };
    let everything = names(browse(&admin, "").await);
    assert_eq!(everything, ["family", "films", "link", "new"]);
    assert_eq!(names(browse(&restricted, "").await), ["films", "new"]);
    let inside = names(browse(&restricted, "films").await);
    assert_eq!(inside, ["..", "Seen film"]);
    for hidden in ["family", "link", "family/Secret%20trip"] {
        let refused = browse(&restricted, hidden).await;
        refused.assert_status(StatusCode::BAD_REQUEST);
        let missing = browse(&restricted, "nowhere").await.text();
        let text = refused
            .text()
            .replace(&hidden.replace("%20", " "), "nowhere");
        assert_eq!(text, missing, "looks like a folder that is not there");
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn permissions_that_control_nothing_are_not_offered(
    pool: PgPool,
) -> Result<()> {
    let ferrex = Fixture::new(pool, None).await?;
    let admin = ferrex.admin("admin1").await?;
    // As on a server that was set up when these were still offered.
    let retired = ["media:read", "media:delete", "sync:manage"];
    for name in retired {
        sqlx::query(
            "WITH permission AS ( \
                 INSERT INTO permissions (name, category) \
                 VALUES ($1, 'media') RETURNING id \
             ) \
             INSERT INTO role_permissions (role_id, permission_id) \
             SELECT r.id, p.id FROM roles r, permission p",
        )
        .bind(name)
        .execute(&ferrex.pool)
        .await?;
    }
    let anna = ferrex.person("anna", &["media:delete"]).await?;

    let list = ferrex.get(&admin, v1::roles::PERMISSIONS).await;
    let list = list.json::<Value>()["data"].clone();
    let names = list.as_array().unwrap().iter();
    let mut names: Vec<_> =
        names.map(|one| one["name"].as_str().unwrap()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "libraries:create",
            "libraries:delete",
            "libraries:scan",
            "libraries:update",
            "media:stream",
            "server:manage_tasks",
            "server:read_logs",
            "server:read_settings",
            "server:reset_database",
            "server:update_settings",
            "sync:create",
            "sync:join",
            "users:create",
            "users:delete",
            "users:manage_roles",
            "users:read",
            "users:share_with",
            "users:update",
        ]
    );
    let roles = ferrex.get(&admin, v1::roles::LIST).await;
    let roles = roles.json::<Value>()["data"]["roles"].clone();
    let user = roles.as_array().unwrap().iter();
    let user = user.clone().find(|role| role["name"] == "user").unwrap();
    assert_eq!(
        user["permissions"],
        json!(["media:stream", "sync:create", "sync:join"])
    );

    // Whoever has one keeps it, and the phone apps still find theirs.
    let own = ferrex.get(&anna, v1::roles::MY_PERMISSIONS).await;
    let own = own.json::<Value>()["data"]["permissions"].clone();
    for name in retired.into_iter().chain(["libraries:read"]) {
        assert_eq!(own[name], json!(true), "{name} in {own}");
    }
    Ok(())
}
