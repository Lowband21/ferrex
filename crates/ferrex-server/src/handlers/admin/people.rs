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
use ferrex_console::{
    people::{Account, Device, Library, People, Role, Wanted},
    rights::{self, Exception},
};
use ferrex_core::{
    api::types::ApiResponse,
    application::rbac_bootstrap::is_offered,
    database::repositories::people as stored,
    domain::{
        content_access::LibraryAccess,
        server_changes::Author,
        users::{
            auth::domain::services::{
                PasswordChangeActor, PasswordChangeRequest,
            },
            rbac::{
                PermissionException, UserPermissions,
                permissions::{USERS_MANAGE_ROLES, USERS_UPDATE},
                roles::USER,
            },
            user::User,
            user_management::AccountRights,
        },
    },
    types::LibraryId,
};
use sqlx::PgPool;
use uuid::Uuid;

/// The list is asked for again afterwards, by those who may see it.
type Done = AppResult<Json<ApiResponse<()>>>;

/// Nobody reads a longer reason.
const LONGEST_REASON: usize = 200;

/// Accounts with their roles and rights, what they see and their devices.
pub async fn everybody(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> AppResult<Json<ApiResponse<People>>> {
    let pool = state.postgres().pool().clone();
    let mut devices = stored::devices(&pool).await?;
    let mut decided = exceptions(&pool).await?;
    let accounts = stored::accounts(&pool).await?;
    let accounts = accounts.into_iter().map(|one| {
        let theirs = devices.extract_if(.., |device| device.account == one.id);
        let devices = theirs.map(|device| Device {
            id: device.id,
            name: device.name,
            platform: device.platform,
            version: device.version,
            seen_at: written(device.seen_at),
            address: device.address,
        });
        let theirs = decided.extract_if(.., |(account, _)| *account == one.id);
        let exceptions = theirs.map(|(_, exception)| exception);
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
            exceptions: exceptions.collect(),
        }
    });
    let accounts = accounts.collect();
    let roles = stored::roles(&pool).await?.into_iter().map(|one| Role {
        id: one.id,
        name: one.name,
        help: one.help,
        rights: one
            .permissions
            .into_iter()
            .filter(|name| is_offered(name))
            .collect(),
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
        rights: rights::all(),
    })))
}

/// What was decided for single accounts, about rights that count.
async fn exceptions(pool: &PgPool) -> AppResult<Vec<(Uuid, Exception)>> {
    let all = stored::exceptions(pool).await?.into_iter();
    let all = all.filter(|one| is_offered(&one.permission));
    let all = all.map(|one| {
        let exception = Exception {
            right: one.permission,
            allowed: one.granted,
            reason: one.reason,
            by: one.decided_by,
        };
        (one.account, exception)
    });
    Ok(all.collect())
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
    let decided = wanted.exceptions.map(checked).transpose()?;
    let decided = decided.filter(|some| !some.is_empty());
    // Whoever may only add accounts adds ordinary ones.
    if wanted.libraries.is_some()
        || decided.is_some()
        || !wanted.roles.iter().all(is_usual)
    {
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
    let rights = AccountRights {
        libraries: Some(access(wanted.libraries)),
        exceptions: decided.map(kept),
    };
    UserService::new(&state)
        .by(author)
        .create_account(new, rights)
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
    let known = exceptions(postgres.pool()).await?.into_iter();
    let known = known.filter(|(account, _)| *account == id);
    let known: Vec<_> = known.map(|(_, exception)| exception).collect();
    let decided = wanted.exceptions.map(checked).transpose()?;
    let decided = decided.filter(|new| !rights::same(new, &known));
    if roles.is_some() || access.is_some() || decided.is_some() {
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
    let rights = AccountRights {
        libraries: access,
        exceptions: decided.map(kept),
    };
    UserService::new(&state)
        .by(author)
        .update_account(id, change, rights)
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

/// Decisions about rights that there are, each with a reason that somebody
/// reads, or none.
fn checked(decided: Vec<Exception>) -> AppResult<Vec<Exception>> {
    let decided = decided.into_iter().map(|one| {
        if !is_offered(&one.right) {
            let words = format!("There is no right called {}", one.right);
            return Err(AppError::bad_request(words));
        }
        let reason = one.reason.map(|reason| reason.trim().to_owned());
        let reason = reason.filter(|reason| !reason.is_empty());
        let length = reason.as_ref().map(|reason| reason.chars().count());
        if length > Some(LONGEST_REASON) {
            return Err(AppError::bad_request("Give a shorter reason"));
        }
        Ok(Exception {
            reason,
            by: None,
            ..one
        })
    });
    decided.collect()
}

fn kept(decided: Vec<Exception>) -> Vec<PermissionException> {
    let decided = decided.into_iter().map(|one| PermissionException {
        permission: one.right,
        granted: one.allowed,
        reason: one.reason,
    });
    decided.collect()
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
