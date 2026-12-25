//! The folder and sharing screens only operate on server-selected subjects.
mod common;
use anyhow::Result;
use axum::http::{StatusCode, header};
use axum_test::{TestResponse, TestServer};
use ferrex_core::api::{
    routes::v1::{admin::MEDIA_ROOT_BROWSER, catalog as routes},
    types::{ApiResponse, admin::MediaRootBrowseResponse, catalog::*},
};
use ferrex_server::infra::startup::NoopStartupHooks;
use sqlx::PgPool;
use std::fs;

async fn directory(
    server: &TestServer,
    login: &str,
) -> CatalogReply<Directory> {
    let response = server
        .get(routes::LIBRARIES)
        .add_header(header::AUTHORIZATION, login)
        .add_header(VERSION_HEADER, VERSION)
        .await;
    response.assert_status_ok();
    response
        .json::<ApiResponse<CatalogReply<Directory>>>()
        .data
        .unwrap()
}
async fn manage(
    server: &TestServer,
    login: &str,
    scope: &Scope,
    action: LibraryAction,
) -> TestResponse {
    server
        .post(routes::MANAGE)
        .add_header(header::AUTHORIZATION, login)
        .add_header(VERSION_HEADER, VERSION)
        .json(&ManageRequest {
            expected: scope.clone(),
            action,
        })
        .await
}

fn result(response: TestResponse, scope: &Scope) -> LibraryResult {
    response.assert_status_ok();
    let reply = response
        .json::<ApiResponse<CatalogReply<LibraryResult>>>()
        .data
        .unwrap();
    assert_eq!(reply.scope, *scope);
    reply.value
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn only_an_owner_can_manage_private_sources_and_reviewed_accounts(
    pool: PgPool,
) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    for name in ["Family/Trips", "Family/Other", "Photos"] {
        fs::create_dir_all(root.join(name))?;
    }
    fs::write(root.join("Family/private-note.txt"), "Local only")?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("Family/Trips"), root.join("Link"))?;
    let app = common::build_test_app_with_media_root(
        pool.clone(),
        &NoopStartupHooks,
        root.clone(),
    )
    .await?;
    let (router, state, _tempdir) = app.into_parts();
    let server = TestServer::new(router.with_state(state.clone()))
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "private_owner").await?;
    let (other, guest) =
        common::create_test_account(&server, &state, "shared_viewer").await?;
    let role = state
        .unit_of_work()
        .rbac
        .get_all_roles()
        .await?
        .into_iter()
        .find(|r| r.name == "admin")
        .unwrap();
    state
        .unit_of_work()
        .rbac
        .assign_user_role(owner, role.id, owner)
        .await?;
    let owner_login = format!("Bearer {token}");
    let guest_login = format!("Bearer {guest}");
    let initial = directory(&server, &owner_login).await;
    let guest = directory(&server, &guest_login).await;
    assert!(initial.value.controls.unwrap().create);
    assert!(!guest.value.controls.unwrap().create);
    let folders = |parent: &str| LibraryAction::Folders {
        parent: parent.into(),
        after: None,
    };
    manage(&server, &guest_login, &guest.scope, folders(""))
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let before = &initial.scope;
    let response =
        manage(&server, &owner_login, before, folders("Family")).await;
    let body = String::from_utf8_lossy(response.as_bytes());
    assert!(
        !body.contains("private-note")
            && !body.contains(root.to_str().unwrap())
    );
    let LibraryResult::Folders { entries, .. } = result(response, before)
    else {
        panic!()
    };
    assert_eq!(
        entries.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        ["Other", "Trips"]
    );
    for (parent, status) in [
        ("../", StatusCode::UNPROCESSABLE_ENTITY),
        ("Link", StatusCode::NOT_FOUND),
        ("/", StatusCode::UNPROCESSABLE_ENTITY),
    ] {
        manage(&server, &owner_login, before, folders(parent))
            .await
            .assert_status(status);
    }
    let create = LibraryAction::Create {
        name: "Journeys".into(),
        roots: vec!["Family/Trips".into(), "Photos".into()],
    };
    let LibraryResult::Created { library } = result(
        manage(&server, &owner_login, before, create.clone()).await,
        before,
    ) else {
        panic!()
    };
    let library = library.id;
    manage(&server, &owner_login, before, create)
        .await
        .assert_status(StatusCode::CONFLICT);
    let current = directory(&server, &owner_login).await;
    assert_eq!(current.value.controls.unwrap().owned, [library]);
    let scope = &current.scope;
    let LibraryResult::Folders { entries, .. } = result(
        manage(&server, &owner_login, scope, folders("")).await,
        scope,
    ) else {
        panic!()
    };
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "Family");
    assert!(!entries[0].selectable);
    manage(&server, &owner_login, scope, folders("Family/Trips"))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let LibraryResult::Scanned { report, .. } = result(
        manage(
            &server,
            &owner_login,
            scope,
            LibraryAction::Scan { library },
        )
        .await,
        scope,
    ) else {
        panic!()
    };
    assert_eq!(report.published, 0);
    let people = || LibraryAction::People {
        library,
        username: "shared_viewer".into(),
        after: None,
    };
    let guest = directory(&server, &guest_login).await;
    assert!(guest.value.libraries.is_empty());
    manage(&server, &guest_login, &guest.scope, people())
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let LibraryResult::People { entries, .. } =
        result(manage(&server, &owner_login, scope, people()).await, scope)
    else {
        panic!()
    };
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    assert_eq!(entry.account_id, other);
    assert!(entry.eligible && !entry.shared);
    let share = |revision, shared| LibraryAction::Share {
        library,
        account_id: other,
        revision,
        shared,
    };
    result(
        manage(&server, &owner_login, scope, share(entry.revision, true)).await,
        scope,
    );
    let shared = directory(&server, &guest_login).await;
    assert_eq!(shared.value.libraries[0].id, library);
    assert!(shared.value.controls.unwrap().owned.is_empty());
    manage(&server, &guest_login, &shared.scope, people())
        .await
        .assert_status(StatusCode::NOT_FOUND);
    manage(&server, &owner_login, scope, share(entry.revision, false))
        .await
        .assert_status(StatusCode::CONFLICT);
    let LibraryResult::People { entries, .. } =
        result(manage(&server, &owner_login, scope, people()).await, scope)
    else {
        panic!()
    };
    assert!(entries[0].shared);
    result(
        manage(
            &server,
            &owner_login,
            scope,
            share(entries[0].revision, false),
        )
        .await,
        scope,
    );
    assert!(
        directory(&server, &guest_login)
            .await
            .value
            .libraries
            .is_empty()
    );
    manage(&server, &owner_login, scope, share(entry.revision, true))
        .await
        .assert_status(StatusCode::CONFLICT);
    // A server administrator can normally browse the media root. Neither that
    // route nor the source picker may reveal a revoked private directory.
    state
        .unit_of_work()
        .rbac
        .assign_user_role(other, role.id, owner)
        .await?;
    let admin = directory(&server, &guest_login).await;
    assert!(admin.value.controls.unwrap().create);
    assert!(admin.value.libraries.is_empty());
    let LibraryResult::Folders { entries, .. } = result(
        manage(&server, &guest_login, &admin.scope, folders("Family")).await,
        &admin.scope,
    ) else {
        panic!()
    };
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "Other");
    manage(&server, &guest_login, &admin.scope, folders("Family/Trips"))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let browse = async |folder: &str| {
        server
            .get(&format!("{MEDIA_ROOT_BROWSER}?path={folder}"))
            .add_header(header::AUTHORIZATION, &guest_login)
            .await
    };
    for (folder, shown) in [
        ("", &["Family"][..]),
        ("Family", &["..", "Other", "private-note.txt"]),
    ] {
        let response = browse(folder).await;
        response.assert_status_ok();
        let listed = response.json::<ApiResponse<MediaRootBrowseResponse>>();
        let entries = listed.data.unwrap().entries;
        let names = entries.iter().map(|entry| entry.name.as_str());
        assert_eq!(names.collect::<Vec<_>>(), shown);
    }
    for hidden in ["Family/Trips", "Photos", "Link"] {
        browse(hidden).await.assert_status(StatusCode::BAD_REQUEST);
    }
    state
        .scan_control()
        .orchestrator()
        .shutdown_filesystem_watchers()
        .await;
    Ok(())
}

#[path = "fixtures/isolated_server.rs"]
mod isolated_server;

/// Start the shipped executable twice. The same login over a disposable
/// database can only use these routes on the explicitly opted-in process.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "starts two isolated server processes"]
async fn isolated_catalog_startup(pool: PgPool) -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, config) = app.into_parts();
    let server = TestServer::new(router.with_state(state.clone()))
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (_, token) =
        common::create_test_account(&server, &state, "isolated_viewer").await?;
    let env = config.path().join("test.env");
    for enabled in [false, true] {
        let child = isolated_server::Running::start(
            &pool,
            root.path(),
            &env,
            &token,
            enabled,
        )
        .await?;
        drop(child);
    }
    Ok(())
}
