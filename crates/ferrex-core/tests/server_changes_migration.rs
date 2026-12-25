//! What the update that brings the record of changes does to a server in use.
#![cfg(feature = "database")]
use ferrex_core::MIGRATOR;
use serde_json::json;
use sqlx::{PgPool, Postgres, migrate::Migrator, pool::PoolConnection};
use std::borrow::Cow;
use uuid::Uuid;

/// Leaves the database as it was before that update.
async fn earlier(pool: &PgPool) -> sqlx::Result<PoolConnection<Postgres>> {
    let earlier = MIGRATOR.iter().filter(|m| m.version < 89).cloned();
    let earlier = Migrator {
        migrations: Cow::Owned(earlier.collect()),
        ..Migrator::DEFAULT
    };
    // The second run has to find what the first has written down.
    let mut one = pool.acquire().await?;
    sqlx::raw_sql("CREATE SCHEMA ferrex; SET search_path = ferrex, public")
        .execute(&mut *one)
        .await?;
    earlier.run(&mut *one).await?;
    Ok(one)
}

#[sqlx::test(migrations = false)]
async fn old_account_edits_are_copied_once(pool: PgPool) -> sqlx::Result<()> {
    let mut one = earlier(&pool).await?;
    let [admin, anna, gone] = [1, 2, 3].map(Uuid::from_u128);
    for (id, name) in [(admin, "admin1"), (anna, "anna")] {
        sqlx::query(
            "INSERT INTO ferrex.users (id, username, display_name) \
             VALUES ($1, $2, $2)",
        )
        .bind(id)
        .bind(name)
        .execute(&pool)
        .await?;
    }
    // One edit is in both tables. The administrator of the second is gone,
    // the third has a damaged id, and an old server wrote only the last.
    for (minute, event, actor, target) in [
        (1, "user_created", json!(admin), json!(anna)),
        (2, "user_updated", json!(gone), json!(anna)),
        (3, "user_deleted", json!(admin), json!(gone)),
        (4, "user_updated", json!("broken"), json!(null)),
        (5, "login_success", json!(admin), json!(admin)),
    ] {
        sqlx::query(
            "INSERT INTO ferrex.security_audit_log \
             (event_type, event_data, created_at) \
             VALUES ($1, $2, to_timestamp($3 * 60))",
        )
        .bind(event)
        .bind(json!({"actor_id": actor, "target_user_id": target}))
        .bind(minute)
        .execute(&pool)
        .await?;
    }
    for (minute, action, target) in
        [(1, "user.create", anna), (6, "user.update", anna)]
    {
        sqlx::query(
            "INSERT INTO ferrex.admin_actions \
             (admin_id, action_type, target_type, target_id, created_at) \
             VALUES ($1, $2, 'user', $3, to_timestamp($4 * 60))",
        )
        .bind(admin)
        .bind(action)
        .bind(target)
        .bind(minute)
        .execute(&pool)
        .await?;
    }

    MIGRATOR.run(&mut *one).await?;

    type Row = (Option<Uuid>, Option<String>, String, String);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT actor_id, actor_name, action, summary \
         FROM ferrex.server_changes ORDER BY changed_at",
    )
    .fetch_all(&pool)
    .await?;
    let by_admin = |action: &str, summary: &str| {
        (
            Some(admin),
            Some("admin1".into()),
            action.into(),
            summary.into(),
        )
    };
    let by_somebody = |action: &str, summary: &str| {
        let name = Some("deleted account".into());
        (None, name, action.into(), summary.into())
    };
    assert_eq!(
        rows,
        [
            by_admin("user.create", "Created the account anna"),
            by_somebody("user.update", "Changed the account anna"),
            by_admin("user.delete", "Deleted an account"),
            by_somebody("user.update", "Changed an account"),
            by_admin("user.update", "Changed the account anna"),
        ]
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn whoever_had_no_role_can_still_play(pool: PgPool) -> sqlx::Result<()> {
    let mut one = earlier(&pool).await?;
    sqlx::raw_sql(
        "INSERT INTO ferrex.roles (name) VALUES ('admin'), ('guest'), ('user');
         INSERT INTO ferrex.users (username, display_name)
         VALUES ('admin1', 'Admin'), ('anna', 'Anna'), ('guest1', 'Guest');
         INSERT INTO ferrex.user_roles (user_id, role_id)
         SELECT u.id, r.id FROM ferrex.users u
         JOIN ferrex.roles r ON r.name || '1' = u.username::text",
    )
    .execute(&pool)
    .await?;

    MIGRATOR.run(&mut *one).await?;

    let roles: Vec<String> = sqlx::query_scalar(
        "SELECT u.username::text || ' ' || r.name FROM ferrex.user_roles had
         JOIN ferrex.users u ON u.id = had.user_id
         JOIN ferrex.roles r ON r.id = had.role_id
         ORDER BY 1",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(roles, ["admin1 admin", "anna user", "guest1 guest"]);
    Ok(())
}
