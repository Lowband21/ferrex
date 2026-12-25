//! Development utilities and handlers
//!
//! This module provides endpoints for development and testing purposes,
//! including database reset functionality. Reset functionality requires
//! admin permissions to prevent accidental data loss.

use ferrex_core::{
    api::types::{
        ApiResponse,
        admin::{ResetDatabaseRequest, ResetDatabaseResult},
    },
    domain::server_changes::{Author, Change, Target},
    domain::users::user::User,
};

use super::backup::{delete_all, may_reset};
use crate::{
    handlers::media::handle_library::delete_library_with_runtime_cleanup,
    infra::{
        app_state::AppState,
        demo_mode,
        errors::{AppError, AppResult},
    },
};

use axum::{Extension, Json, extract::State};
use serde::Serialize;
use sqlx::PgPool;
use tracing::{info, warn};
use uuid::Uuid;

/// Response for reset check endpoint
#[derive(Debug, Serialize)]
pub struct ResetCheckResponse {
    /// Whether the server is in development mode
    pub is_development: bool,
    /// Whether reset functionality is available
    pub can_reset: bool,
    /// Current number of users
    pub user_count: usize,
    /// Current number of libraries
    pub library_count: usize,
    /// Current number of media items
    pub media_count: usize,
}

#[derive(Debug, Default)]
struct UserCleanupCounts {
    sessions: usize,
    watch_status: usize,
}

fn is_full_clear(request: &ResetDatabaseRequest) -> bool {
    request.reset_users && request.reset_libraries && request.reset_media
}

fn invoking_user_last(
    mut users: Vec<User>,
    invoking_user_id: Uuid,
) -> Vec<User> {
    if let Some(index) =
        users.iter().position(|user| user.id == invoking_user_id)
    {
        let invoking_user = users.remove(index);
        users.push(invoking_user);
    }
    users
}

fn checked_i64_count(value: i64, label: &str) -> AppResult<usize> {
    usize::try_from(value).map_err(|_| {
        AppError::internal(format!(
            "Invalid {label} row count returned by database"
        ))
    })
}

fn checked_u64_count(value: u64, label: &str) -> AppResult<usize> {
    usize::try_from(value).map_err(|_| {
        AppError::internal(format!(
            "{label} row count exceeds this platform's limit"
        ))
    })
}

async fn count_media_items(
    pool: &PgPool,
    library_ids: &[Uuid],
) -> AppResult<usize> {
    if library_ids.is_empty() {
        return Ok(0);
    }

    let count = sqlx::query_scalar!(
        r#"
        SELECT (
            (SELECT COUNT(*) FROM movie_references WHERE library_id = ANY($1))
            + (SELECT COUNT(*) FROM series WHERE library_id = ANY($1))
            + (SELECT COUNT(*) FROM season_references WHERE library_id = ANY($1))
            + (
                SELECT COUNT(*)
                FROM episode_references er
                JOIN series s ON s.id = er.series_id
                WHERE s.library_id = ANY($1)
            )
        )::bigint AS "count!"
        "#,
        library_ids,
    )
    .fetch_one(pool)
    .await
    .map_err(AppError::from)?;

    checked_i64_count(count, "media")
}

async fn prepare_user_reset(
    pool: &PgPool,
    invoking_user_id: Uuid,
) -> AppResult<UserCleanupCounts> {
    let mut tx = pool.begin().await.map_err(AppError::from)?;

    // These sync FKs use restrictive defaults instead of cascading from users.
    sqlx::query!("DELETE FROM sync_session_history")
        .execute(&mut *tx)
        .await
        .map_err(AppError::from)?;
    sqlx::query!("DELETE FROM sync_sessions")
        .execute(&mut *tx)
        .await
        .map_err(AppError::from)?;

    // A grantor can otherwise be kept alive by grants owned by another user.
    // Preserve the grants themselves so the invoking administrator retains
    // recovery authority until their user is deliberately deleted last.
    sqlx::query!("UPDATE user_permissions SET granted_by = NULL")
        .execute(&mut *tx)
        .await
        .map_err(AppError::from)?;
    sqlx::query!("UPDATE user_roles SET granted_by = NULL")
        .execute(&mut *tx)
        .await
        .map_err(AppError::from)?;

    // A device session can also cascade through `first_authenticated_by`, even
    // when it belongs to the invoking user. Anchor their devices to their owner
    // and detach their bearer sessions from the secondary device FK so deleting
    // another user cannot invalidate the administrator's recovery session.
    sqlx::query!(
        r#"
        UPDATE auth_device_sessions
        SET first_authenticated_by = user_id
        WHERE user_id = $1
          AND first_authenticated_by <> user_id
        "#,
        invoking_user_id,
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::from)?;
    sqlx::query!(
        r#"
        UPDATE auth_sessions
        SET device_session_id = NULL
        WHERE user_id = $1
        "#,
        invoking_user_id,
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::from)?;

    // Count sessions now but leave them user-owned. Their FK cascade runs with
    // each user deletion, which keeps the invoking administrator's sessions
    // usable if an earlier user cannot be deleted.
    let sessions = sqlx::query_scalar!(
        r#"SELECT COUNT(*)::bigint AS "count!" FROM auth_sessions"#
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::from)?;
    let watch_status = sqlx::query!("DELETE FROM user_watch_progress")
        .execute(&mut *tx)
        .await
        .map_err(AppError::from)?
        .rows_affected()
        + sqlx::query!("DELETE FROM user_completed_media")
            .execute(&mut *tx)
            .await
            .map_err(AppError::from)?
            .rows_affected()
        + sqlx::query!("DELETE FROM user_episode_state")
            .execute(&mut *tx)
            .await
            .map_err(AppError::from)?
            .rows_affected()
        + sqlx::query!("DELETE FROM user_view_history")
            .execute(&mut *tx)
            .await
            .map_err(AppError::from)?
            .rows_affected();

    // These operational/authentication records either have SET NULL ownership
    // or no owner FK and would otherwise survive a first-run reset.
    sqlx::query!("DELETE FROM auth_events")
        .execute(&mut *tx)
        .await
        .map_err(AppError::from)?;
    sqlx::query!("DELETE FROM login_attempts")
        .execute(&mut *tx)
        .await
        .map_err(AppError::from)?;
    sqlx::query!("DELETE FROM rate_limit_state")
        .execute(&mut *tx)
        .await
        .map_err(AppError::from)?;
    sqlx::query!("DELETE FROM setup_claims")
        .execute(&mut *tx)
        .await
        .map_err(AppError::from)?;
    sqlx::query!("DELETE FROM auth_security_settings")
        .execute(&mut *tx)
        .await
        .map_err(AppError::from)?;

    tx.commit().await.map_err(AppError::from)?;

    Ok(UserCleanupCounts {
        sessions: checked_i64_count(sessions, "session")?,
        watch_status: checked_u64_count(watch_status, "watch status")?,
    })
}

/// What the reset is about to erase, if anything.
fn reset_change(
    request: &ResetDatabaseRequest,
    users: &[User],
    libraries: &[ferrex_core::types::library::Library],
    media_count: usize,
) -> Option<Change> {
    let mut erased = Vec::new();
    if request.reset_users {
        erased.push("all accounts");
    }
    if request.reset_libraries {
        erased.push("all libraries");
    }
    if request.reset_media {
        erased.push("all media");
    }
    if erased.is_empty() {
        return None;
    }
    let accounts = users.iter().map(|user| &user.username);
    let names = libraries.iter().map(|library| &library.name);
    let change = Change::new(
        "server.reset",
        Target::server(),
        format!("Erased {}", erased.join(", ")),
    )
    .before(serde_json::json!({
        "accounts": accounts.collect::<Vec<_>>(),
        "libraries": names.collect::<Vec<_>>(),
        "media_items": media_count,
    }))
    .naming(libraries.iter().map(|library| library.id));
    Some(change)
}

/// Check if database reset is available
///
/// This endpoint returns information about the current database state
/// and whether reset functionality is available.
pub async fn check_reset_status(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> AppResult<Json<ApiResponse<ResetCheckResponse>>> {
    // Check if user has admin permissions
    let perms = state
        .unit_of_work()
        .rbac
        .get_user_permissions(user.id)
        .await
        .map_err(|e| {
            AppError::internal(format!("Failed to get permissions: {}", e))
        })?;

    let can_reset = perms.has_permission("server:reset_database")
        || perms.has_role("admin");

    // Get current counts
    let users =
        state
            .unit_of_work()
            .users
            .get_all_users()
            .await
            .map_err(|e| {
                AppError::internal(format!("Failed to get users: {}", e))
            })?;

    let libraries = state
        .unit_of_work()
        .libraries
        .list_libraries()
        .await
        .map_err(|e| {
            AppError::internal(format!("Failed to get libraries: {}", e))
        })?;
    let libraries = demo_mode::filter_libraries(&state, libraries);
    let library_ids = libraries
        .iter()
        .map(|library| *library.id.as_uuid())
        .collect::<Vec<_>>();
    let postgres = state.postgres();
    let media_count = count_media_items(postgres.pool(), &library_ids).await?;

    let response = ResetCheckResponse {
        is_development: cfg!(debug_assertions),
        can_reset,
        user_count: users.len(),
        library_count: libraries.len(),
        media_count,
    };

    Ok(Json(ApiResponse::success(response)))
}

/// What `admin::backup::start_from_nothing` does, for apps that know only this
/// address. They get the counts that they expect.
async fn clear_everything(
    state: &AppState,
    user: &User,
    author: Author,
) -> AppResult<Json<ApiResponse<ResetDatabaseResult>>> {
    let postgres = state.postgres();
    let pool = postgres.pool();
    let libraries = sqlx::query_scalar!("SELECT id FROM libraries")
        .fetch_all(pool)
        .await
        .map_err(AppError::from)?;
    let media_deleted = count_media_items(pool, &libraries).await?;
    let sessions = sqlx::query_scalar!(
        r#"SELECT COUNT(*)::bigint AS "count!" FROM auth_sessions"#
    )
    .fetch_one(pool)
    .await
    .map_err(AppError::from)?;
    let had = delete_all(state, user, author).await?.holds;
    Ok(Json(ApiResponse::success(ResetDatabaseResult {
        users_deleted: checked_u64_count(had.people, "user")?,
        sessions_deleted: checked_i64_count(sessions, "session")?,
        libraries_deleted: checked_u64_count(had.libraries, "library")?,
        media_deleted,
        watch_status_deleted: checked_u64_count(had.watched, "watch status")?,
        ..ResetDatabaseResult::default()
    })))
}

/// Reset parts of the database for testing
///
/// This endpoint allows resetting various parts of the database
/// to restore the first-run experience. Requires admin permissions.
pub async fn reset_database(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Json(request): Json<ResetDatabaseRequest>,
) -> AppResult<Json<ApiResponse<ResetDatabaseResult>>> {
    may_reset(&state, &user).await?;

    // Verify confirmation
    if request.confirmation != "RESET_DATABASE" {
        return Err(AppError::bad_request(
            "Invalid confirmation. Must be 'RESET_DATABASE'",
        ));
    }

    if request.reset_media && !request.reset_libraries {
        return Err(AppError::bad_request(
            "Media reset requires library reset so runtime state is cleaned safely",
        ));
    }

    warn!(
        "Database reset requested with options: users={}, libraries={}, media={}",
        request.reset_users, request.reset_libraries, request.reset_media
    );

    if is_full_clear(&request) {
        return clear_everything(&state, &user, author).await;
    }

    let invoking_user_id = user.id;
    let postgres = state.postgres();
    let pool = postgres.pool();
    let mut result = ResetDatabaseResult::default();

    // Resolve and count every target before mutating the database. This keeps
    // the response tied to the exact library/user set selected for this run.
    let libraries = if request.reset_libraries {
        let libraries = state
            .unit_of_work()
            .libraries
            .list_libraries()
            .await
            .map_err(|e| {
            AppError::internal(format!("Failed to get libraries: {e}"))
        })?;
        demo_mode::filter_libraries(&state, libraries)
    } else {
        Vec::new()
    };
    let library_ids = libraries
        .iter()
        .map(|library| *library.id.as_uuid())
        .collect::<Vec<_>>();
    let media_count = count_media_items(pool, &library_ids).await?;

    let users = if request.reset_users {
        state
            .unit_of_work()
            .users
            .get_all_users()
            .await
            .map_err(|e| {
                AppError::internal(format!("Failed to get users: {e}"))
            })?
    } else {
        Vec::new()
    };

    // Recorded first: a reset that stops halfway has erased something too.
    author
        .record(
            pool,
            reset_change(&request, &users, &libraries, media_count),
        )
        .await?;

    // Delete library-owned data before users. A failed library cascade must not
    // leave the installation without the administrator who can repair it.
    if request.reset_libraries {
        info!("Resetting library data...");

        for library in libraries {
            delete_library_with_runtime_cleanup(&state, &author, library.id)
                .await
                .map_err(|e| {
                    AppError::internal(format!(
                        "Failed to delete library {}: {}",
                        library.id, e
                    ))
                })?;
            result.libraries_deleted += 1;
        }
        result.media_deleted = media_count;

        info!(
            "Library data reset complete. {} libraries and {} media items deleted",
            result.libraries_deleted, result.media_deleted
        );
    }

    if request.reset_users {
        info!("Resetting user data...");

        let cleanup_counts = prepare_user_reset(pool, invoking_user_id).await?;

        // Preserve the invoking administrator and their role until every other
        // user deletion succeeds. If an earlier delete fails, they can log in
        // again and retry or repair the remaining state.
        for user in invoking_user_last(users, invoking_user_id) {
            state
                .unit_of_work()
                .users
                .delete_user(user.id)
                .await
                .map_err(|e| {
                    AppError::internal(format!(
                        "Failed to delete user {}: {}",
                        user.id, e
                    ))
                })?;
            result.users_deleted += 1;
        }

        result.sessions_deleted = cleanup_counts.sessions;
        result.watch_status_deleted = cleanup_counts.watch_status;

        info!(
            "User data reset complete. {} users, {} sessions, and {} watch rows deleted",
            result.users_deleted,
            result.sessions_deleted,
            result.watch_status_deleted
        );
    }

    if request.reset_media {
        info!(
            "Media reset completed through library-owned cascades: {} logical media items deleted",
            result.media_deleted
        );
    }

    info!("Database reset completed successfully");

    Ok(Json(ApiResponse::success(result)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_user(id: Uuid, username: &str) -> User {
        let now = chrono::Utc::now();
        User {
            id,
            username: username.to_string(),
            display_name: username.to_string(),
            avatar_url: None,
            created_at: now,
            updated_at: now,
            last_login: None,
            is_active: true,
            email: None,
            preferences: Default::default(),
        }
    }

    #[test]
    fn test_reset_request_validation() {
        let valid = ResetDatabaseRequest::clear_all_data();

        assert!(is_full_clear(&valid));
        assert!(valid.reset_users);
        assert!(valid.reset_libraries);
        assert!(valid.reset_media);
        assert_eq!(valid.confirmation, "RESET_DATABASE");

        let invalid = ResetDatabaseRequest {
            reset_users: true,
            reset_libraries: true,
            reset_media: false,
            confirmation: "wrong".to_string(),
        };

        // Should be invalid
        assert_ne!(invalid.confirmation, "RESET_DATABASE");
        assert!(!is_full_clear(&invalid));
    }

    #[test]
    fn invoking_administrator_is_always_deleted_last() {
        let first_id = Uuid::new_v4();
        let invoking_id = Uuid::new_v4();
        let third_id = Uuid::new_v4();
        let users = vec![
            test_user(invoking_id, "invoking"),
            test_user(first_id, "first"),
            test_user(third_id, "third"),
        ];

        let ordered = invoking_user_last(users, invoking_id);
        let ordered_ids =
            ordered.iter().map(|user| user.id).collect::<Vec<_>>();

        assert_eq!(ordered_ids, vec![first_id, third_id, invoking_id]);
    }

    #[test]
    fn missing_invoking_user_does_not_reorder_targets() {
        let first_id = Uuid::new_v4();
        let second_id = Uuid::new_v4();
        let users =
            vec![test_user(first_id, "first"), test_user(second_id, "second")];

        let ordered = invoking_user_last(users, Uuid::new_v4());
        let ordered_ids =
            ordered.iter().map(|user| user.id).collect::<Vec<_>>();

        assert_eq!(ordered_ids, vec![first_id, second_id]);
    }
}
