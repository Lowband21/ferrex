//! Looking after accounts: everybody in one answer, and what can be done about
//! them.

use crate::{
    handlers::users::{CreateUserParams, UpdateUserParams, UserService},
    infra::{
        app_state::AppState,
        errors::{AppError, AppResult},
    },
};
use axum::{
    Extension, Json,
    extract::{Path, State},
};
use chrono::{DateTime, SecondsFormat, Utc};
use ferrex_console::people::{Account, Device, Library, People, Role, Wanted};
use ferrex_core::{
    api::types::ApiResponse,
    database::repositories::people as stored,
    domain::{
        content_access::LibraryAccess,
        server_changes::Author,
        users::{
            auth::domain::services::{
                PasswordChangeActor, PasswordChangeRequest,
            },
            rbac::{
                UserPermissions,
                permissions::{USERS_MANAGE_ROLES, USERS_UPDATE},
                roles::USER,
            },
            user::User,
        },
    },
    types::LibraryId,
};
use uuid::Uuid;

/// The list is asked for again afterwards, by those who may see it.
type Done = AppResult<Json<ApiResponse<()>>>;

/// Accounts with their roles, what they see and their devices.
pub async fn everybody(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> AppResult<Json<ApiResponse<People>>> {
    let pool = state.postgres().pool().clone();
    let mut devices = stored::devices(&pool).await?;
    let accounts = stored::accounts(&pool).await?;
    let accounts = accounts.into_iter().map(|one| {
        let theirs = devices.extract_if(.., |device| device.account == one.id);
        let devices = theirs.map(|device| Device {
            id: device.id,
            name: device.name,
            platform: device.platform,
            version: device.version,
            seen_at: written(device.seen_at),
        });
        Account {
            you: one.id == user.id,
            id: one.id,
            username: one.username,
            name: one.name,
            active: one.active,
            created_at: written(one.created_at),
            seen_at: one.seen_at.map(written),
            roles: one.roles,
            libraries: (!one.everything).then_some(one.libraries),
            devices: devices.collect(),
        }
    });
    let accounts = accounts.collect();
    let roles = stored::roles(&pool).await?.into_iter().map(|one| Role {
        id: one.id,
        name: one.name,
        help: one.help,
    });
    let libraries = stored::libraries(&pool, user.id).await?;
    let libraries = libraries.into_iter().map(|one| Library {
        id: one.id,
        name: one.name,
    });
    Ok(Json(ApiResponse::success(People {
        accounts,
        roles: roles.collect(),
        libraries: libraries.collect(),
    })))
}

/// Adds an account.
pub async fn add(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Extension(permissions): Extension<UserPermissions>,
    Json(wanted): Json<Wanted>,
) -> Done {
    let missing = |what: &str| AppError::bad_request(what);
    let username = wanted.username.as_deref().map(str::trim);
    let username = username.filter(|name| !name.is_empty());
    let username =
        username.ok_or_else(|| missing("Choose what they type to sign in"))?;
    let password = wanted
        .password
        .ok_or_else(|| missing("Choose a password"))?;
    let postgres = state.postgres();
    let roles = stored::roles(postgres.pool()).await?;
    let is_usual = |id: &Uuid| {
        roles.iter().any(|role| role.id == *id && role.name == USER)
    };
    // Whoever may only add accounts adds ordinary ones.
    if wanted.libraries.is_some() || !wanted.roles.iter().all(is_usual) {
        ask_for(&permissions, USERS_MANAGE_ROLES)?;
    }
    let new = CreateUserParams {
        username: username.to_owned(),
        display_name: wanted.name.trim().to_owned(),
        password,
        role_ids: some_role(wanted.roles)?,
        is_active: wanted.active,
        created_by: Some(user.id),
        ..Default::default()
    };
    UserService::new(&state)
        .by(author)
        .create_account(new, access(wanted.libraries))
        .await?;
    Ok(Json(ApiResponse::success(())))
}

/// Changes an account, all of it or nothing. Whoever sends it need only have
/// the permission for what is different.
pub async fn change(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Extension(permissions): Extension<UserPermissions>,
    Path(id): Path<Uuid>,
    Json(wanted): Json<Wanted>,
) -> Done {
    let postgres = state.postgres();
    let mut known = stored::accounts(postgres.pool()).await?.into_iter();
    let was = known
        .find(|account| account.id == id)
        .ok_or_else(|| AppError::not_found("There is no such account"))?;

    let name = wanted.name.trim();
    let name = (name != was.name).then(|| name.to_owned());
    let active = (wanted.active != was.active).then_some(wanted.active);
    let password = wanted.password.map(|new_password| PasswordChangeRequest {
        user_id: id,
        new_password,
        current_password: None,
        actor: PasswordChangeActor::AdminInitiated {
            admin_user_id: user.id,
        },
        context: None,
    });
    if name.is_some() || active.is_some() || password.is_some() {
        ask_for(&permissions, USERS_UPDATE)?;
    }
    let roles = some_role(wanted.roles)?;
    let roles = (!same(&roles, &was.roles)).then_some(roles);
    let seen = (!was.everything).then_some(was.libraries);
    let access = match (&wanted.libraries, &seen) {
        (None, None) => None,
        (Some(some), Some(seen)) if same(some, seen) => None,
        _ => Some(access(wanted.libraries)),
    };
    if roles.is_some() || access.is_some() {
        ask_for(&permissions, USERS_MANAGE_ROLES)?;
    }
    let change = UpdateUserParams {
        display_name: name,
        is_active: active,
        role_ids: roles,
        updated_by: user.id,
        password_change: password,
        ..Default::default()
    };
    UserService::new(&state)
        .by(author)
        .update_account(id, change, access)
        .await?;
    Ok(Json(ApiResponse::success(())))
}

/// Deletes an account with everything that belongs to it.
pub async fn remove(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Path(id): Path<Uuid>,
) -> Done {
    let service = UserService::new(&state).by(author);
    service.delete_user(id, user.id).await?;
    Ok(Json(ApiResponse::success(())))
}

/// Signs somebody out on all of their devices.
pub async fn sign_out(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Path(id): Path<Uuid>,
) -> Done {
    let service = UserService::new(&state).by(author);
    service.sign_out(id, user.id).await?;
    Ok(Json(ApiResponse::success(())))
}

/// Signs one device of somebody out and forgets it.
pub async fn remove_device(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Path((id, device)): Path<(Uuid, Uuid)>,
) -> Done {
    let service = UserService::new(&state).by(author);
    service.remove_device(id, device, user.id).await?;
    Ok(Json(ApiResponse::success(())))
}

fn ask_for(
    permissions: &UserPermissions,
    permission: &'static str,
) -> AppResult<()> {
    if permissions.allows(permission) {
        return Ok(());
    }
    let refusal = format!("This needs the permission {permission}");
    Err(AppError::forbidden(refusal))
}

/// Without any role nobody could watch anything.
fn some_role(roles: Vec<Uuid>) -> AppResult<Vec<Uuid>> {
    if roles.is_empty() {
        return Err(AppError::bad_request("Choose at least one role"));
    }
    Ok(roles)
}

fn access(libraries: Option<Vec<Uuid>>) -> LibraryAccess {
    libraries.map_or(LibraryAccess::Everything, |some| {
        LibraryAccess::Only(some.into_iter().map(LibraryId).collect())
    })
}

/// Whether both have the same ids, in any order.
fn same(one: &[Uuid], other: &[Uuid]) -> bool {
    one.iter().all(|id| other.contains(id))
        && other.iter().all(|id| one.contains(id))
}

fn written(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}
