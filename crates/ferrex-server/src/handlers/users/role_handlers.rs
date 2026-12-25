//! Role and permission management endpoints
//!
//! These endpoints allow administrators to manage roles and permissions
//! in the RBAC system.

use axum::{
    Extension, Json,
    extract::{Path, State},
};
use ferrex_core::{
    api::types::ApiResponse,
    application::rbac_bootstrap::is_offered,
    database::{
        repositories::rbac::PostgresRbacRepository,
        repository_ports::rbac::RbacRepository,
    },
    domain::server_changes::Author,
    domain::users::{
        rbac::{OverridePermissionRequest, Permission, Role, UserPermissions},
        user::User,
    },
};
use serde::Serialize;
use uuid::Uuid;

use crate::{
    handlers::users::UserService,
    infra::{
        app_state::AppState,
        errors::{AppError, AppResult},
    },
};

/// Response containing all roles in the system
#[derive(Debug, Serialize)]
pub struct RolesResponse {
    pub roles: Vec<RoleWithPermissions>,
}

/// Role with its associated permissions
#[derive(Debug, Serialize)]
pub struct RoleWithPermissions {
    #[serde(flatten)]
    pub role: Role,
    pub permissions: Vec<String>,
}

/// Get all roles in the system, with the permissions that control something
///
/// Requires: users:manage_roles permission
pub async fn list_roles_handler(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> AppResult<Json<ApiResponse<RolesResponse>>> {
    require_permission(&state, user.id, "users:manage_roles").await?;

    let roles = state.unit_of_work().rbac.get_all_roles().await?;

    // For each role, get its permissions
    let mut roles_with_perms = Vec::with_capacity(roles.len());
    for role in roles {
        let mut permissions: Vec<String> = sqlx::query_scalar!(
            "SELECT p.name FROM permissions p JOIN role_permissions rp ON rp.permission_id = p.id WHERE rp.role_id = $1 ORDER BY p.name",
            role.id
        ).fetch_all(state.postgres().pool()).await?;
        permissions.retain(|name| is_offered(name));

        roles_with_perms.push(RoleWithPermissions { role, permissions });
    }

    Ok(Json(ApiResponse::success(RolesResponse {
        roles: roles_with_perms,
    })))
}

/// Get all permissions that people can be given
///
/// Requires: users:manage_roles permission
pub async fn list_permissions_handler(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> AppResult<Json<ApiResponse<Vec<Permission>>>> {
    require_permission(&state, user.id, "users:manage_roles").await?;
    let mut permissions =
        state.unit_of_work().rbac.get_all_permissions().await?;
    permissions.retain(|permission| is_offered(&permission.name));

    Ok(Json(ApiResponse::success(permissions)))
}

/// Get a user's effective permissions
///
/// Requires: users:read permission (or requesting own permissions)
pub async fn get_user_permissions_handler(
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
    Extension(current_user): Extension<User>,
) -> AppResult<Json<ApiResponse<UserPermissions>>> {
    if current_user.id != user_id {
        require_permission(&state, current_user.id, "users:read").await?;
    }
    require_user(&state, user_id).await?;

    let permissions = state
        .unit_of_work()
        .rbac
        .get_user_permissions(user_id)
        .await?;

    Ok(Json(ApiResponse::success(permissions)))
}

/// Assign roles to a user
///
/// Requires: users:manage_roles permission
pub async fn assign_user_roles_handler(
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
    Extension(admin): Extension<User>,
    Extension(author): Extension<Author>,
    Json(request): Json<Vec<Uuid>>,
) -> AppResult<Json<ApiResponse<()>>> {
    require_permission(&state, admin.id, "users:manage_roles").await?;
    crate::handlers::users::UserService::new(&state)
        .by(author)
        .update_user(
            user_id,
            crate::handlers::users::UpdateUserParams {
                role_ids: Some(request),
                updated_by: admin.id,
                ..Default::default()
            },
        )
        .await?;

    Ok(Json(ApiResponse::success(())))
}

/// Override a specific permission for a user
///
/// Requires: users:manage_roles permission
pub async fn override_user_permission_handler(
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
    Extension(admin): Extension<User>,
    Extension(author): Extension<Author>,
    Extension(own): Extension<UserPermissions>,
    Json(request): Json<OverridePermissionRequest>,
) -> AppResult<Json<ApiResponse<()>>> {
    require_permission(&state, admin.id, "users:manage_roles").await?;
    if request.granted && !own.allows(&request.permission) {
        return Err(AppError::forbidden(
            "You can only give permissions that you have yourself",
        ));
    }
    require_user(&state, user_id).await?;
    UserService::new(&state)
        .protect_administrators(user_id, admin.id)
        .await?;
    PostgresRbacRepository::new(state.postgres().pool().clone())
        .by(author)
        .override_user_permission(
            user_id,
            &request.permission,
            request.granted,
            admin.id,
            request.reason,
        )
        .await?;

    Ok(Json(ApiResponse::success(())))
}

/// Get current user's permissions (convenience endpoint)
///
/// No additional permissions required - users can always check their own
pub async fn get_my_permissions_handler(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> AppResult<Json<ApiResponse<UserPermissions>>> {
    let permissions = state
        .unit_of_work()
        .rbac
        .get_user_permissions(user.id)
        .await?;

    Ok(Json(ApiResponse::success(permissions)))
}

async fn require_permission(
    state: &AppState,
    user_id: Uuid,
    permission: &str,
) -> AppResult<()> {
    let permissions = state
        .unit_of_work()
        .rbac
        .get_user_permissions(user_id)
        .await?;
    if permissions.has_role("admin") || permissions.has_permission(permission) {
        Ok(())
    } else {
        Err(AppError::forbidden("Insufficient permissions"))
    }
}

async fn require_user(state: &AppState, user_id: Uuid) -> AppResult<()> {
    state
        .unit_of_work()
        .users
        .get_user_by_id(user_id)
        .await?
        .ok_or_else(|| AppError::not_found("User not found"))?;
    Ok(())
}
