use crate::domain::users::auth::infrastructure::repositories::connection::{
    AuthConnection, AuthConnectionGuard,
};
use async_trait::async_trait;
use serde_json::json;
use sqlx::{Connection, PgPool};
use std::collections::HashMap;
use uuid::Uuid;

use crate::database::repository_ports::rbac::RbacRepository;
use crate::domain::server_changes::{Author, Change, Target};
use crate::domain::users::rbac::{
    Permission, PermissionCategory, PermissionException, Role, UserPermissions,
};
use crate::error::{MediaError, Result};

/// PostgreSQL-backed implementation of RBAC repository operations.
#[derive(Clone)]
pub struct PostgresRbacRepository {
    pool: AuthConnection,
    author: Author,
}

impl PostgresRbacRepository {
    pub fn new(pool: PgPool) -> Self {
        Self::with_connection(AuthConnection::Pool(pool))
    }

    pub(crate) fn with_connection(pool: AuthConnection) -> Self {
        Self {
            pool,
            author: Author::default(),
        }
    }

    /// Where permission overrides come from, for the record of changes. Roles
    /// are recorded with the account they belong to.
    pub fn by(mut self, author: Author) -> Self {
        self.author = author;
        self
    }

    async fn acquire(&self) -> Result<AuthConnectionGuard> {
        self.pool
            .acquire()
            .await
            .map_err(|err| MediaError::Internal(err.to_string()))
    }
}

/// Role grants first, then user overrides on top, independent of row order.
/// Duplicate role grants collapse exactly like the former `SELECT DISTINCT`.
fn fold_permission_grants(
    grants: Vec<(String, bool, i32)>,
) -> HashMap<String, bool> {
    let mut permissions = HashMap::new();
    let mut overrides = Vec::new();
    for (name, granted, priority) in grants {
        if priority == 0 {
            permissions.insert(name, true);
        } else {
            overrides.push((name, granted));
        }
    }
    for (name, granted) in overrides {
        permissions.insert(name, granted);
    }
    permissions
}

#[async_trait]
impl RbacRepository for PostgresRbacRepository {
    /// Get all permissions for a user (from roles + overrides).
    ///
    /// Runs on one pooled connection with two statements: the user's roles and
    /// a combined grant list where role grants (priority 0) and per-user
    /// overrides (priority 1) are tagged so the fold below reproduces the
    /// historical rules exactly: every role permission is granted, and a user
    /// override always wins, including `granted = false` revoking a role grant.
    async fn get_user_permissions(
        &self,
        user_id: Uuid,
    ) -> Result<UserPermissions> {
        let mut connection = self.acquire().await?;

        let roles: Vec<Role> = sqlx::query_as!(
            Role,
            r#"
            SELECT r.id, r.name, r.description, r.is_system as "is_system!",
                   EXTRACT(EPOCH FROM r.created_at)::BIGINT as "created_at!"
            FROM roles r
            INNER JOIN user_roles ur ON r.id = ur.role_id
            WHERE ur.user_id = $1
            ORDER BY r.name
            "#,
            user_id
        )
        .fetch_all(&mut *connection)
        .await?;

        // `priority` tags each row as a role grant (0) or a per-user
        // override (1) for the fold.
        let grants: Vec<(String, bool, i32)> = sqlx::query!(
            r#"
            SELECT p.name AS "name!", true AS "granted!", 0 AS "priority!"
            FROM permissions p
            INNER JOIN role_permissions rp ON p.id = rp.permission_id
            INNER JOIN user_roles ur ON rp.role_id = ur.role_id
            WHERE ur.user_id = $1
            UNION ALL
            SELECT p.name, up.granted, 1
            FROM user_permissions up
            INNER JOIN permissions p ON up.permission_id = p.id
            WHERE up.user_id = $1
            "#,
            user_id
        )
        .fetch_all(&mut *connection)
        .await?
        .into_iter()
        .map(|row| (row.name, row.granted, row.priority))
        .collect();

        Ok(UserPermissions {
            user_id,
            roles,
            permissions: fold_permission_grants(grants),
            permission_details: None, // We'll populate this if needed
        })
    }

    async fn get_all_roles(&self) -> Result<Vec<Role>> {
        let roles = sqlx::query_as!(
            Role,
            r#"
            SELECT id, name, description, is_system as "is_system!",
                   EXTRACT(EPOCH FROM created_at)::BIGINT as "created_at!"
            FROM roles
            ORDER BY name
            "#
        )
        .fetch_all(&mut *self.acquire().await?)
        .await?;

        Ok(roles)
    }

    async fn get_all_permissions(&self) -> Result<Vec<Permission>> {
        let permissions = sqlx::query_as!(
            Permission,
            r#"
            SELECT id, name, category, description
            FROM permissions
            ORDER BY category, name
            "#
        )
        .fetch_all(&mut *self.acquire().await?)
        .await?;

        Ok(permissions)
    }

    async fn assign_user_role(
        &self,
        user_id: Uuid,
        role_id: Uuid,
        granted_by: Uuid,
    ) -> Result<()> {
        sqlx::query!(
            r#"
            INSERT INTO user_roles (user_id, role_id, granted_by, granted_at)
            VALUES ($1, $2, $3, NOW())
            ON CONFLICT (user_id, role_id) DO NOTHING
            "#,
            user_id,
            role_id,
            granted_by
        )
        .execute(&mut *self.acquire().await?)
        .await?;

        Ok(())
    }

    async fn remove_user_role(
        &self,
        user_id: Uuid,
        role_id: Uuid,
    ) -> Result<()> {
        sqlx::query!(
            r#"
            DELETE FROM user_roles
            WHERE user_id = $1 AND role_id = $2
            "#,
            user_id,
            role_id
        )
        .execute(&mut *self.acquire().await?)
        .await?;

        Ok(())
    }

    /// Remove user role with atomic check for last admin
    async fn remove_user_role_atomic(
        &self,
        user_id: Uuid,
        role_id: Uuid,
        check_last_admin: bool,
    ) -> Result<()> {
        let mut connection = self.acquire().await?;
        let mut tx = connection.begin().await.map_err(|e| {
            MediaError::Internal(format!("Failed to start transaction: {}", e))
        })?;

        if check_last_admin {
            // Check if this is the admin role
            let is_admin_role: bool = sqlx::query_scalar!(
                r#"
                SELECT EXISTS(
                    SELECT 1 FROM roles
                    WHERE id = $1 AND name = 'admin'
                ) as "exists!"
                "#,
                role_id
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| {
                MediaError::Internal(format!(
                    "Failed to check if admin role: {}",
                    e
                ))
            })?;

            if is_admin_role {
                // Lock all admin users except the one whose role is being removed
                let admin_users: Vec<Uuid> = sqlx::query_scalar!(
                    r#"
                    SELECT u.id
                    FROM users u
                    INNER JOIN user_roles ur ON u.id = ur.user_id
                    INNER JOIN roles r ON ur.role_id = r.id
                    WHERE r.name = 'admin'
                    AND u.id != $1
                    FOR UPDATE OF u
                    "#,
                    user_id
                )
                .fetch_all(&mut *tx)
                .await
                .map_err(|e| {
                    MediaError::Internal(format!(
                        "Failed to lock admin users: {}",
                        e
                    ))
                })?;

                if admin_users.is_empty() {
                    tx.rollback().await.map_err(|e| {
                        MediaError::Internal(format!(
                            "Failed to rollback transaction: {}",
                            e
                        ))
                    })?;
                    return Err(MediaError::Conflict(
                        "Cannot remove admin role from the last admin"
                            .to_string(),
                    ));
                }
            }
        }

        // Remove the role
        let result = sqlx::query!(
            r#"
            DELETE FROM user_roles
            WHERE user_id = $1 AND role_id = $2
            "#,
            user_id,
            role_id
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Failed to remove user role: {}", e))
        })?;

        if result.rows_affected() == 0 {
            tx.rollback().await.map_err(|e| {
                MediaError::Internal(format!(
                    "Failed to rollback transaction: {}",
                    e
                ))
            })?;
            return Err(MediaError::NotFound(
                "User role assignment not found".to_string(),
            ));
        }

        tx.commit().await.map_err(|e| {
            MediaError::Internal(format!("Failed to commit transaction: {}", e))
        })?;

        tracing::info!(
            "Atomically removed role {} from user {} with last admin check: {}",
            role_id,
            user_id,
            check_last_admin
        );
        Ok(())
    }

    async fn override_user_permission(
        &self,
        user_id: Uuid,
        permission: &str,
        granted: bool,
        granted_by: Uuid,
        reason: Option<String>,
    ) -> Result<()> {
        let mut connection = self.acquire().await?;
        let mut tx = connection.begin().await?;

        // First get the permission ID
        let permission_id = sqlx::query!(
            r#"
            SELECT id FROM permissions WHERE name = $1
            "#,
            permission
        )
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| {
            MediaError::NotFound(format!(
                "Permission '{}' not found",
                permission
            ))
        })?
        .id;
        let user = Target::find_user(&mut *tx, user_id).await?;
        let before = sqlx::query!(
            r#"
            SELECT granted, reason FROM user_permissions
            WHERE user_id = $1 AND permission_id = $2
            FOR UPDATE
            "#,
            user_id,
            permission_id
        )
        .fetch_optional(&mut *tx)
        .await?;
        let (was_granted, old_reason) = before
            .map(|row| (Some(row.granted), row.reason))
            .unwrap_or_default();
        let verb = if granted { "Allowed" } else { "Denied" };
        let summary = format!("{verb} {permission} for {}", user.name());
        let change = Change::edit(
            "user.permission",
            user,
            json!({permission: was_granted, "reason": old_reason}),
            json!({permission: granted, "reason": reason}),
            |_| summary,
        );

        // Insert or update the override
        sqlx::query!(
            r#"
            INSERT INTO user_permissions (user_id, permission_id, granted, granted_by, granted_at, reason)
            VALUES ($1, $2, $3, $4, NOW(), $5)
            ON CONFLICT (user_id, permission_id)
            DO UPDATE SET
                granted = EXCLUDED.granted,
                granted_by = EXCLUDED.granted_by,
                granted_at = EXCLUDED.granted_at,
                reason = EXCLUDED.reason
            "#,
            user_id,
            permission_id,
            granted,
            granted_by,
            reason
        )
            .execute(&mut *tx)
            .await?;
        self.author
            .with_account(Some(granted_by))
            .record(&mut *tx, change)
            .await?;
        tx.commit().await?;

        Ok(())
    }

    async fn get_permission_exceptions(
        &self,
        user_id: Uuid,
    ) -> Result<Vec<PermissionException>> {
        let exceptions = sqlx::query_as!(
            PermissionException,
            r#"
            SELECT p.name AS permission, up.granted, up.reason
            FROM user_permissions up
            JOIN permissions p ON p.id = up.permission_id
            WHERE up.user_id = $1
            ORDER BY p.name
            "#,
            user_id
        )
        .fetch_all(&mut *self.acquire().await?)
        .await?;

        Ok(exceptions)
    }

    async fn remove_permission_exception(
        &self,
        user_id: Uuid,
        permission: &str,
        removed_by: Uuid,
    ) -> Result<()> {
        let mut connection = self.acquire().await?;
        let mut tx = connection.begin().await?;
        let removed = sqlx::query!(
            r#"
            DELETE FROM user_permissions up
            USING permissions p
            WHERE up.user_id = $1 AND p.id = up.permission_id AND p.name = $2
            RETURNING up.granted, up.reason
            "#,
            user_id,
            permission
        )
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(was) = removed {
            let user = Target::find_user(&mut *tx, user_id).await?;
            let summary =
                format!("Left {permission} to the roles of {}", user.name());
            let change = Change::new("user.permission", user, summary)
                .before(json!({permission: was.granted, "reason": was.reason}));
            self.author
                .with_account(Some(removed_by))
                .record(&mut *tx, change)
                .await?;
        }
        tx.commit().await?;

        Ok(())
    }

    async fn get_admin_count(
        &self,
        exclude_user_id: Option<Uuid>,
    ) -> Result<usize> {
        let count = if let Some(exclude_id) = exclude_user_id {
            sqlx::query_scalar!(
                r#"
                SELECT COUNT(DISTINCT u.id) as "count!"
                FROM users u
                INNER JOIN user_roles ur ON u.id = ur.user_id
                INNER JOIN roles r ON ur.role_id = r.id
                WHERE r.name = 'admin'
                AND u.id != $1
                "#,
                exclude_id
            )
            .fetch_one(&mut *self.acquire().await?)
            .await
            .map_err(|e| {
                MediaError::Internal(format!("Failed to count admins: {}", e))
            })?
        } else {
            sqlx::query_scalar!(
                r#"
                SELECT COUNT(DISTINCT u.id) as "count!"
                FROM users u
                INNER JOIN user_roles ur ON u.id = ur.user_id
                INNER JOIN roles r ON ur.role_id = r.id
                WHERE r.name = 'admin'
                "#
            )
            .fetch_one(&mut *self.acquire().await?)
            .await
            .map_err(|e| {
                MediaError::Internal(format!("Failed to count admins: {}", e))
            })?
        };

        Ok(count as usize)
    }

    async fn user_has_role(
        &self,
        user_id: Uuid,
        role_name: &str,
    ) -> Result<bool> {
        let has_role = sqlx::query_scalar!(
            r#"
            SELECT EXISTS(
                SELECT 1
                FROM user_roles ur
                INNER JOIN roles r ON ur.role_id = r.id
                WHERE ur.user_id = $1 AND r.name = $2
            ) as "exists!"
            "#,
            user_id,
            role_name
        )
        .fetch_one(&mut *self.acquire().await?)
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Failed to check user role: {}", e))
        })?;

        Ok(has_role)
    }

    async fn get_users_with_role(&self, role_name: &str) -> Result<Vec<Uuid>> {
        let user_ids = sqlx::query_scalar!(
            r#"
            SELECT u.id
            FROM users u
            INNER JOIN user_roles ur ON u.id = ur.user_id
            INNER JOIN roles r ON ur.role_id = r.id
            WHERE r.name = $1
            "#,
            role_name
        )
        .fetch_all(&mut *self.acquire().await?)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to get users with role: {}",
                e
            ))
        })?;

        Ok(user_ids)
    }

    async fn another_administrator_can_sign_in(
        &self,
        besides: Uuid,
    ) -> Result<bool> {
        let one = sqlx::query_scalar!(
            r#"
            SELECT EXISTS (
                SELECT 1 FROM users u
                JOIN user_credentials c ON c.user_id = u.id
                JOIN user_roles ur ON ur.user_id = u.id
                JOIN roles r ON r.id = ur.role_id
                WHERE r.name = 'admin' AND u.is_active AND u.id <> $1
                AND c.password_hash <> '!'
            ) AS "one!"
            "#,
            besides
        )
        .fetch_one(&mut *self.acquire().await?)
        .await?;
        Ok(one)
    }

    async fn upsert_role(
        &self,
        role_id: Uuid,
        name: &str,
        description: &str,
        is_system: bool,
    ) -> Result<()> {
        sqlx::query!(
            r#"
            INSERT INTO roles (id, name, description, is_system)
            VALUES ($1, $2, $3, $4)
            ON CONFLICT (name) DO UPDATE
            SET description = EXCLUDED.description,
                is_system = EXCLUDED.is_system
            "#,
            role_id,
            name,
            description,
            is_system
        )
        .execute(&mut *self.acquire().await?)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to upsert role '{}': {}",
                name, e
            ))
        })?;

        Ok(())
    }

    async fn upsert_permission(
        &self,
        name: &str,
        category: PermissionCategory,
        description: &str,
    ) -> Result<Uuid> {
        let row = sqlx::query!(
            r#"
            INSERT INTO permissions (name, category, description)
            VALUES ($1, $2, $3)
            ON CONFLICT (name) DO UPDATE
            SET category = EXCLUDED.category,
                description = EXCLUDED.description
            RETURNING id
            "#,
            name,
            category.as_str(),
            description
        )
        .fetch_one(&mut *self.acquire().await?)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to upsert permission '{}': {}",
                name, e
            ))
        })?;

        Ok(row.id)
    }

    async fn assign_permission_to_role(
        &self,
        role_id: Uuid,
        permission_id: Uuid,
    ) -> Result<()> {
        sqlx::query!(
            r#"
            INSERT INTO role_permissions (role_id, permission_id)
            VALUES ($1, $2)
            ON CONFLICT (role_id, permission_id) DO NOTHING
            "#,
            role_id,
            permission_id
        )
        .execute(&mut *self.acquire().await?)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to assign permission {} to role {}: {}",
                permission_id, role_id, e
            ))
        })?;

        Ok(())
    }
}

impl std::fmt::Debug for PostgresRbacRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PostgresRbacRepository")
            .finish_non_exhaustive()
    }
}
