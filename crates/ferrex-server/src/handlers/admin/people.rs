//! Looking after accounts: everybody in one answer, and what can be done about
//! them.

use crate::{
    handlers::users::{
        CreateUserParams, UpdateUserParams, UserService,
        auth::middleware::ValidatedAuthSessionContext, map_auth_facade_error,
    },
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
    browser,
    people::{Account, Device, Library, People, Role, Seen, Wanted},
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
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// The list is asked for again afterwards, by those who may see it.
type Done = AppResult<Json<ApiResponse<()>>>;

/// Nobody reads a longer reason.
const LONGEST_REASON: usize = 200;

/// Nobody has more browsers than that. But a program can sign in anew with
/// every question that it has.
const MOST_SIGN_INS: i64 = 20;

/// Accounts with their roles and rights, what they see and their devices.
pub async fn everybody(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    here: Option<Extension<ValidatedAuthSessionContext>>,
) -> AppResult<Json<ApiResponse<People>>> {
    let pool = state.postgres().pool().clone();
    let here = here.map(|Extension(session)| session.session_id);
    let mut devices = stored::devices(&pool).await?;
    let mut sign_ins = stored::sign_ins(&pool, MOST_SIGN_INS).await?;
    let mut decided = exceptions(&pool).await?;
    let accounts = stored::accounts(&pool).await?;
    let accounts = accounts.into_iter().map(|one| {
        let theirs = devices.extract_if(.., |device| device.account == one.id);
        let devices = theirs.map(|device| Device {
            here: author.device == Some(device.id),
            id: device.id,
            name: device.name,
            platform: device.platform,
            version: device.version,
            seen_at: written(device.seen_at),
            address: device.address,
        });
        let theirs = sign_ins.extract_if(.., |other| other.account == one.id);
        let mut unlisted = 0;
        let browsers = theirs.map(|other| {
            unlisted = (other.all - MOST_SIGN_INS).max(0) as u64;
            let here = here == Some(other.session);
            let (agent, address) = if here {
                // It says right now what it is and where.
                let address = author.address.map(|one| one.to_string());
                (author.agent.clone(), address)
            } else {
                (other.agent, other.address)
            };
            let agent = agent.unwrap_or_default();
            Device {
                id: other.id,
                name: browser::program(&agent),
                platform: browser::platform(&agent).map(Into::into),
                version: None,
                seen_at: written(other.seen_at),
                address,
                here,
            }
        });
        let mut devices = devices.chain(browsers).collect::<Vec<_>>();
        devices.sort_by(|one, other| other.seen_at.cmp(&one.seen_at));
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
            devices,
            unlisted,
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
/// the permission for what is different from what they saw.
pub async fn change(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Extension(permissions): Extension<UserPermissions>,
    Path(id): Path<Uuid>,
    Json(wanted): Json<Wanted>,
) -> Done {
    let mut store = state.postgres().pool().acquire().await?;
    let now = stored::seen(&mut store, id).await?;
    drop(store);
    let now =
        now.ok_or_else(|| AppError::not_found("There is no such account"))?;
    let seen = wanted.seen.map(as_stored);
    // An older console does not tell what it saw.
    let was = seen.as_ref().unwrap_or(&now);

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
    let set = |ids: &Vec<Uuid>| ids.iter().copied().collect::<BTreeSet<_>>();
    let roles = (set(&roles) != was.roles).then_some(roles);
    let access = (wanted.libraries.as_ref().map(set) != was.libraries)
        .then(|| access(wanted.libraries));
    let decided = wanted.exceptions.map(checked).transpose()?;
    let decided = decided.filter(|new| by_name(new) != was.exceptions);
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
        .update_account(id, change, rights, Some(was))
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

/// Signs one device or browser of somebody out and forgets it.
pub async fn remove_device(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Path((id, device)): Path<(Uuid, Uuid)>,
) -> Done {
    let service = UserService::new(&state).by(author.clone());
    let pool = state.postgres().pool().clone();
    let mut is_browser = false;
    // At any moment a browser can go on in another session.
    while let Some(session) = stored::session_of(&pool, id, device).await? {
        is_browser = true;
        service.protect_administrators(id, user.id).await?;
        let auth = state.auth_facade();
        let ended = auth.end_user_session(&author, id, session).await;
        ended.map_err(map_auth_facade_error)?;
    }
    if !is_browser {
        service.remove_device(id, device, user.id).await?;
    }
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

fn by_name(decided: &[Exception]) -> BTreeMap<String, (bool, Option<String>)> {
    let decided = decided.iter().cloned();
    decided
        .map(|one| (one.right, (one.allowed, one.reason)))
        .collect()
}

/// What somebody saw, to compare it with what is stored.
fn as_stored(seen: Seen) -> stored::Seen {
    stored::Seen {
        exceptions: by_name(&seen.exceptions),
        name: seen.name,
        active: seen.active,
        roles: seen.roles.into_iter().collect(),
        libraries: seen.libraries.map(|some| some.into_iter().collect()),
    }
}

fn access(libraries: Option<Vec<Uuid>>) -> LibraryAccess {
    libraries.map_or(LibraryAccess::Everything, |some| {
        LibraryAccess::Only(some.into_iter().map(LibraryId).collect())
    })
}

fn written(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}
