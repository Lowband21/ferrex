//! Administrative changes leave a record that outlives everything they touch.
use anyhow::Result;
use axum::{
    Router,
    http::{Method, StatusCode},
};
use axum_test::{TestResponse, TestServer};
use ferrex_core::api::routes::v1;
use ferrex_server::infra::{app_state::AppState, startup::NoopStartupHooks};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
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
