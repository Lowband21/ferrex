//! Who can read the problems of which library over HTTP.
use anyhow::Result;
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use ferrex_core::{api::routes::v1, types::LibraryId};
use ferrex_server::infra::startup::NoopStartupHooks;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use uuid::Uuid;

mod common;

async fn library_with_problems(pool: &PgPool) -> Result<LibraryId> {
    let id = LibraryId(Uuid::now_v7());
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'movies',ARRAY['/synthetic'])")
        .bind(id.to_uuid())
        .bind(format!("problems-{id}"))
        .execute(pool)
        .await?;
    for (file, code, kind, solved) in [
        ("a.mkv", "media_match_not_found", "unmatched", false),
        ("b.mkv", "media_match_ambiguous", "ambiguous", false),
        ("c.mkv", "file_empty", "unreadable", true),
    ] {
        sqlx::query(
            "INSERT INTO media_problems(library_id,path,code,kind,message,source,finding,resolved_at) VALUES($1,$2,$3,$4,'Synthetic.',$2,false,CASE WHEN $5 THEN now() END)",
        )
        .bind(id.to_uuid())
        .bind(format!("/synthetic/{id}/{file}"))
        .bind(code)
        .bind(kind)
        .bind(solved)
        .execute(pool)
        .await?;
    }
    Ok(id)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn problems_are_for_those_who_may_scan_the_library(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _dir) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let (owner, owner_token) =
        common::create_test_account(&server, &state, "problems_owner").await?;
    let (scoped, scoped_token) =
        common::create_test_account(&server, &state, "problems_scoped").await?;
    let (_, viewer_token) =
        common::create_test_account(&server, &state, "problems_viewer").await?;
    let uow = state.unit_of_work();
    let roles = uow.rbac.get_all_roles().await?;
    let admin = roles.iter().find(|role| role.name == "admin").unwrap();
    for account in [owner, scoped] {
        uow.rbac
            .assign_user_role(account, admin.id, account)
            .await?;
    }
    let (allowed, hidden) = (
        library_with_problems(&pool).await?,
        library_with_problems(&pool).await?,
    );
    let owner = format!("Bearer {owner_token}");
    let scoped_auth = format!("Bearer {scoped_token}");
    server
        .put(&format!("/api/v1/admin/users/{scoped}/content-access"))
        .add_header("authorization", owner.as_str())
        .json(&json!({"expected_revision":1,"all_libraries":false,"library_ids":[allowed]}))
        .await
        .assert_status_ok();

    let read = async |auth: &str, query: &str| {
        server
            .get(&format!("{}?{query}", v1::admin::MEDIA_PROBLEMS))
            .add_header("authorization", auth)
            .await
    };
    let files = async |auth: &str, query: &str| {
        let response = read(auth, query).await;
        response.assert_status_ok();
        let body = response.json::<Value>();
        let mut files: Vec<_> = body["data"]["problems"]
            .as_array()
            .unwrap()
            .iter()
            .map(|problem| {
                (
                    problem["library_id"].as_str().unwrap().to_string(),
                    problem["code"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        files.sort();
        (
            files,
            body["data"]["next_cursor"].as_str().map(String::from),
        )
    };

    assert_eq!(files(&owner, "").await.0.len(), 6);
    assert_eq!(files(&owner, "unresolved=true").await.0.len(), 4);
    let of_hidden = format!("library={hidden}&kind=ambiguous");
    assert_eq!(
        files(&owner, &of_hidden).await.0,
        vec![(hidden.to_string(), "media_match_ambiguous".to_string())]
    );
    let (first, cursor) = files(&owner, "limit=4").await;
    let (rest, end) =
        files(&owner, &format!("limit=4&cursor={}", cursor.unwrap())).await;
    assert_eq!((first.len(), rest.len(), end), (4, 2, None));
    for query in ["cursor=nonsense", "kind=nonsense"] {
        read(&owner, query)
            .await
            .assert_status(StatusCode::BAD_REQUEST);
    }

    let (seen, _) = files(&scoped_auth, "").await;
    assert_eq!(seen.len(), 3);
    assert!(
        seen.iter()
            .all(|(library, _)| *library == allowed.to_string())
    );
    read(&scoped_auth, &of_hidden)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    read(&format!("Bearer {viewer_token}"), "")
        .await
        .assert_status(StatusCode::FORBIDDEN);
    server
        .get(v1::admin::MEDIA_PROBLEMS)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    Ok(())
}
