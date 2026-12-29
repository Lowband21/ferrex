#![cfg(feature = "database")]

use crate::application::rbac_bootstrap::{is_offered, offered};
use crate::database::repositories::{
    channels::PostgresChannelRepository,
    content_access::PostgresContentAccessRepository,
    people::{self, Seen},
    rbac::PostgresRbacRepository,
    users::PostgresUsersRepository,
};
use crate::domain::content_access::LibraryAccess;
use crate::domain::users::auth::domain::services::{
    OpenIdGrant, PasswordChangeActor, PasswordChangeRequest,
};
use crate::domain::users::auth::domain::value_objects::RevocationReason;
use crate::domain::users::auth::infrastructure::repositories::connection::{
    AuthConnection, AuthTransaction,
};
use std::cmp;
use std::sync::Arc;

use chrono::Utc;
use serde_json::{Value, json};
use thiserror::Error;
use uuid::Uuid;

use crate::database::repository_ports::{
    rbac::RbacRepository, security_settings::SecuritySettingsRepository,
    users::UsersRepository,
};
use crate::domain::server_changes::{Author, Change, Target};
use crate::domain::users::auth::policy::{
    PasswordPolicy, PasswordPolicyCheck, PasswordPolicyRule,
};
use crate::domain::users::auth::{
    AuthCrypto,
    domain::services::{AuthenticationError, AuthenticationService},
};
use crate::domain::users::rbac::{
    PermissionException, Role, UserPermissions,
    permissions::USERS_MANAGE_ROLES, roles,
};
use crate::domain::users::user::User;
use crate::error::{MediaError, Result as CoreResult};
use crate::types::LibraryId;

#[derive(Clone)]
pub struct UserAdministrationService {
    users: Arc<dyn UsersRepository>,
    rbac: Arc<dyn RbacRepository>,
    security: Arc<dyn SecuritySettingsRepository>,
    crypto: Arc<AuthCrypto>,
    auth: Arc<AuthenticationService>,
    pool: sqlx::PgPool,
    author: Author,
}

impl std::fmt::Debug for UserAdministrationService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserAdministrationService")
            .field("users_repo", &Arc::strong_count(&self.users))
            .field("rbac_repo", &Arc::strong_count(&self.rbac))
            .field("security_repo", &Arc::strong_count(&self.security))
            .finish()
    }
}

impl UserAdministrationService {
    pub fn new(
        users: Arc<dyn UsersRepository>,
        rbac: Arc<dyn RbacRepository>,
        security: Arc<dyn SecuritySettingsRepository>,
        crypto: Arc<AuthCrypto>,
        auth: Arc<AuthenticationService>,
        pool: sqlx::PgPool,
    ) -> Self {
        Self {
            users,
            rbac,
            security,
            crypto,
            auth,
            pool,
            author: Author::default(),
        }
    }

    /// Where the changes come from. Each command names the account itself.
    pub fn by(mut self, author: Author) -> Self {
        self.author = author;
        self
    }

    // All account writers take the same role-row lock before the target user
    // lock. This serializes last-active-admin checks across server processes.
    async fn begin_operation(
        &self,
        user_id: Option<Uuid>,
    ) -> Result<(Self, AuthTransaction), UserAdminError> {
        let mut tx = self.pool.begin().await.map_err(MediaError::from)?;
        sqlx::query!("SELECT id FROM roles WHERE name = 'admin' FOR UPDATE")
            .fetch_optional(&mut *tx)
            .await
            .map_err(MediaError::from)?;
        if let Some(id) = user_id {
            let exists = sqlx::query_scalar!(
                "SELECT id FROM users WHERE id = $1 FOR UPDATE",
                id
            )
            .fetch_optional(&mut *tx)
            .await
            .map_err(MediaError::from)?;
            if exists.is_none() {
                return Err(UserAdminError::UserNotFound);
            }
        }
        let tx = Arc::new(tokio::sync::Mutex::new(Some(crate::domain::users::auth::infrastructure::repositories::connection::CommittedAuthTransaction::new(tx, self.auth.revocations()))));
        let connection = AuthConnection::Transaction(tx.clone());
        let mut service = self.clone();
        service.users = Arc::new(PostgresUsersRepository::with_connection(
            connection.clone(),
        ));
        service.rbac = Arc::new(
            PostgresRbacRepository::with_connection(connection)
                .by(self.author.clone()),
        );
        service.auth = Arc::new(self.auth.in_transaction(tx.clone()));
        Ok((service, tx))
    }

    async fn commit(tx: AuthTransaction) -> Result<(), UserAdminError> {
        tx.lock()
            .await
            .take()
            .expect("active account transaction")
            .commit()
            .await
            .map_err(MediaError::from)?;
        Ok(())
    }

    pub async fn create_user(
        &self,
        command: CreateUserCommand,
    ) -> Result<UserAdminRecord, UserAdminError> {
        self.create_account(command, AccountRights::default()).await
    }

    /// Creates an account with rights of its own from the start. Whoever adds
    /// it and may not decide about accounts passes on what they see.
    pub async fn create_account(
        &self,
        command: CreateUserCommand,
        rights: AccountRights,
    ) -> Result<UserAdminRecord, UserAdminError> {
        let creator = command.created_by;
        let author = self.author.with_account(creator);
        let (service, tx) = self.begin_operation(None).await?;
        let record = service.create_user_inner(command).await?;
        let (user, mut after) =
            (&record.user, account(&record.user, &record.roles));
        let by = creator.unwrap_or(user.id);
        let editor = match creator {
            Some(id) => Some(service.rbac.get_user_permissions(id).await?),
            None => None,
        };
        let decides = editor
            .as_ref()
            .is_none_or(|editor| editor.allows(USERS_MANAGE_ROLES));
        let access = match decides {
            true => rights.libraries,
            false => Some(Self::passed_on(&tx, by).await?),
        };
        let mut named = Vec::new();
        if let Some(access @ LibraryAccess::Only(_)) = &access {
            let seen = Self::see(&tx, user.id, by, access).await?;
            if let Some(Change {
                after: Some(seen),
                libraries,
                ..
            }) = seen
            {
                after["library_access"] = seen;
                named = libraries;
            }
        }
        let change = Change::new(
            "user.create",
            Target::user(user.id, &user.username),
            format!("Created the account {}", user.username),
        )
        .after(after)
        .naming(named.into_iter().map(LibraryId));
        Self::record(&tx, &author, change).await?;

        // Whoever may add accounts may add ordinary ones.
        let ordinary = record.roles.iter().all(|role| role.name == roles::USER);
        let was = match ordinary {
            true => service.rbac.get_user_permissions(user.id).await?,
            false => UserPermissions::default(),
        };
        if let Some(exceptions) = rights.exceptions {
            service.set_exceptions(user.id, by, exceptions).await?;
        }
        if let Some(editor) = editor {
            let is = service.rbac.get_user_permissions(user.id).await?;
            Self::check_rights(&editor, &was, &is)?;
        }
        Self::commit(tx).await?;
        Ok(record)
    }

    /// Resolve a verified issuer/subject pair. Only the server's explicit
    /// policy may create an account. Provider names are display hints, never
    /// a lookup key, a role or evidence that a local account is theirs.
    pub async fn open_id_account(
        &self,
        issuer: &str,
        subject: &str,
        name: Option<&str>,
        new_accounts: Option<LibraryAccess>,
    ) -> Result<OpenIdGrant, UserAdminError> {
        let (service, tx) = self.begin_operation(None).await?;
        // An empty server must still be claimed locally. Serialize this with
        // account creation and deletion, including two concurrent callbacks.
        if !service
            .rbac
            .another_administrator_can_sign_in(Uuid::nil())
            .await?
        {
            return Err(UserAdminError::PermissionDenied(
                "Set up an administrator first".into(),
            ));
        }
        let found =
            {
                let mut guard = tx.lock().await;
                let db = guard.as_mut().expect("active account transaction");
                sqlx::query!(
                r#"SELECT user_id, oidc_link AS "link!" FROM user_credentials
                   WHERE oidc_issuer = $1 AND oidc_subject = $2"#,
                issuer, subject
            ).fetch_optional(&mut **db).await.map_err(MediaError::from)?
            };
        if let Some(row) = found {
            Self::commit(tx).await?;
            return Ok(OpenIdGrant {
                account: row.user_id,
                link: row.link,
            });
        }
        let access = new_accounts.ok_or_else(|| {
            UserAdminError::PermissionDenied(
                "Link this identity from your Ferrex account".into(),
            )
        })?;
        let role =
            service
                .find_role_by_name(roles::USER)
                .await?
                .ok_or_else(|| {
                    UserAdminError::Internal("Viewer role is missing".into())
                })?;
        let id = Uuid::now_v7();
        let link = Uuid::new_v4();
        let username =
            format!("oidc-{}", &Uuid::new_v4().simple().to_string()[..20]);
        let display = name
            .map(str::trim)
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 100
                    && !s.chars().any(char::is_control)
            })
            .unwrap_or(&username)
            .to_owned();
        let now = Utc::now();
        let user = User {
            id,
            username,
            display_name: display,
            avatar_url: None,
            created_at: now,
            updated_at: now,
            last_login: None,
            is_active: true,
            email: None,
            preferences: Default::default(),
        };
        // An impossible PHC hash leaves local login closed until an
        // administrator explicitly sets a password.
        service.users.create_user_with_password(&user, "!").await?;
        service.rbac.assign_user_role(id, role.id, id).await?;
        // Set either policy explicitly, independent of the schema's
        // default for locally created accounts.
        Self::see(&tx, id, id, &access).await?;
        {
            let mut guard = tx.lock().await;
            let db = guard.as_mut().expect("active account transaction");
            sqlx::query!(
                "UPDATE user_credentials SET oidc_issuer = $2, oidc_subject = $3, oidc_link = $4
                 WHERE user_id = $1 AND oidc_link IS NULL",
                id, issuer, subject, link
            ).execute(&mut **db).await.map_err(MediaError::from)?;
        }
        let mut after = account(&user, &[role]);
        after["all_libraries"] = (access == LibraryAccess::Everything).into();
        let change = Change::new(
            "user.oidc_create",
            Target::user(id, &user.username),
            format!(
                "Created the viewer account {} through OpenID Connect",
                user.username
            ),
        )
        .after(after);
        Self::record(&tx, &self.author, change).await?;
        Self::commit(tx).await?;
        Ok(OpenIdGrant { account: id, link })
    }

    /// Creates the first account. Nobody can sign in before it exists, so the
    /// record of changes names the new account itself.
    pub async fn set_up(
        &self,
        command: CreateUserCommand,
    ) -> Result<UserAdminRecord, UserAdminError> {
        let (service, tx) = self.begin_operation(None).await?;
        let record = service.create_user_inner(command).await?;
        let author = self.author.with_account(Some(record.user.id));
        let change = Change::new(
            "server.setup",
            Target::user(record.user.id, &record.user.username),
            format!(
                "Set up the server and created the account {}",
                record.user.username
            ),
        )
        .after(account(&record.user, &record.roles));
        Self::record(&tx, &author, change).await?;
        Self::commit(tx).await?;
        Ok(record)
    }

    pub async fn update_user(
        &self,
        user_id: Uuid,
        command: UpdateUserCommand,
    ) -> Result<UserAdminRecord, UserAdminError> {
        self.update_account(user_id, command, AccountRights::default(), None)
            .await
    }

    /// Changes an account and its rights, or nothing at all, such as when the
    /// account is not what somebody has `seen` any more.
    pub async fn update_account(
        &self,
        user_id: Uuid,
        command: UpdateUserCommand,
        rights: AccountRights,
        seen: Option<&Seen>,
    ) -> Result<UserAdminRecord, UserAdminError> {
        let editor = command.updated_by;
        let author = self.author.with_account(Some(editor));
        let deactivating = command.is_active == Some(false);
        let (service, tx) = self.begin_operation(Some(user_id)).await?;
        service.protect_administrators(user_id, editor).await?;
        if let Some(seen) = seen {
            Self::is_still(&tx, user_id, seen).await?;
        }
        let own = service.rbac.get_user_permissions(editor).await?;
        let was = service.rbac.get_user_permissions(user_id).await?;
        let (record, change) =
            service.update_user_inner(user_id, command).await?;
        if deactivating {
            self.leave_channels(&tx, user_id).await?;
        }
        Self::record(&tx, &author, change).await?;
        if let Some(access) = &rights.libraries {
            let change = Self::see(&tx, user_id, editor, access).await?;
            Self::record(&tx, &author, change).await?;
        }
        if let Some(exceptions) = rights.exceptions {
            service.set_exceptions(user_id, editor, exceptions).await?;
        }
        let is = service.rbac.get_user_permissions(user_id).await?;
        Self::check_rights(&own, &was, &is)?;
        Self::commit(tx).await?;
        Ok(record)
    }

    /// Whoever saves a form that was filled before somebody else changed the
    /// account would undo that without a word.
    async fn is_still(
        tx: &AuthTransaction,
        user_id: Uuid,
        seen: &Seen,
    ) -> Result<(), UserAdminError> {
        let mut guard = tx.lock().await;
        let connection =
            &mut **guard.as_mut().expect("active account transaction");
        // The account is locked already, but what it may see is not.
        sqlx::query!(
            "SELECT account_id FROM account_content_policies \
             WHERE account_id = $1 FOR UPDATE",
            user_id
        )
        .fetch_optional(&mut *connection)
        .await
        .map_err(MediaError::from)?;
        let now = people::seen(connection, user_id)
            .await?
            .ok_or(UserAdminError::UserNotFound)?;
        match seen.outdated(&now) {
            None => Ok(()),
            Some(parts) => Err(UserAdminError::Conflict(format!(
                "This account was changed meanwhile: {parts}. Look at it \
                 again before you save"
            ))),
        }
    }

    /// Allows and denies single permissions, and leaves the others to the
    /// roles. What an older server knew and this one does not offer stays.
    async fn set_exceptions(
        &self,
        user_id: Uuid,
        by: Uuid,
        wanted: Vec<PermissionException>,
    ) -> Result<(), UserAdminError> {
        let was = self.rbac.get_permission_exceptions(user_id).await?;
        for old in was.iter().filter(|old| is_offered(&old.permission)) {
            if wanted.iter().all(|new| new.permission != old.permission) {
                self.rbac
                    .remove_permission_exception(user_id, &old.permission, by)
                    .await?;
            }
        }
        for new in wanted.into_iter().filter(|new| !was.contains(new)) {
            let PermissionException {
                permission,
                granted,
                reason,
            } = new;
            self.rbac
                .override_user_permission(
                    user_id,
                    &permission,
                    granted,
                    by,
                    reason,
                )
                .await?;
        }
        Ok(())
    }

    /// Nobody gives what they do not have, or takes something from themselves.
    fn check_rights(
        editor: &UserPermissions,
        was: &UserPermissions,
        is: &UserPermissions,
    ) -> Result<(), UserAdminError> {
        let gains = |right: &&str| is.allows(right) && !was.allows(right);
        let mut gained = offered().filter(gains);
        if let Some(right) = gained.find(|right| !editor.allows(right)) {
            return Err(UserAdminError::PermissionDenied(format!(
                "You can only give rights that you have yourself, and \
                 {right} is not one of them"
            )));
        }
        let loses = |right: &str| was.allows(right) && !is.allows(right);
        if editor.user_id == is.user_id && offered().any(loses) {
            return Err(UserAdminError::Validation(
                "You cannot take a right away from yourself".into(),
            ));
        }
        Ok(())
    }

    /// Signs somebody out on all of their devices.
    pub async fn sign_out(
        &self,
        user_id: Uuid,
        by: Uuid,
    ) -> Result<(), UserAdminError> {
        let author = self.author.with_account(Some(by));
        let (service, tx) = self.begin_operation(Some(user_id)).await?;
        service.protect_administrators(user_id, by).await?;
        let user = service
            .users
            .get_user_by_id(user_id)
            .await?
            .ok_or(UserAdminError::UserNotFound)?;
        let sessions = service.auth.list_sessions_for_user(user_id).await?;
        service
            .auth
            .revoke_all_sessions_for_user(user_id, RevocationReason::UserLogout)
            .await?;
        self.leave_channels(&tx, user_id).await?;
        let change = Change::new(
            "user.sign_out",
            Target::user(user.id, &user.username),
            format!("Signed {} out everywhere", user.username),
        )
        .before(json!({"sessions": sessions.len()}));
        Self::record(&tx, &author, change).await?;
        Self::commit(tx).await
    }

    /// Signs one device of somebody out and forgets it.
    pub async fn remove_device(
        &self,
        user_id: Uuid,
        device_id: Uuid,
        by: Uuid,
    ) -> Result<(), UserAdminError> {
        self.protect_administrators(user_id, by).await?;
        let author = self.author.with_account(Some(by));
        self.auth.remove_device(&author, user_id, device_id).await?;
        Ok(())
    }

    /// Without this, whoever may change accounts could lock the
    /// administrators out.
    pub async fn protect_administrators(
        &self,
        user_id: Uuid,
        by: Uuid,
    ) -> Result<(), UserAdminError> {
        if self.rbac.user_has_role(user_id, "admin").await?
            && !self.rbac.user_has_role(by, "admin").await?
        {
            return Err(UserAdminError::PermissionDenied(
                "Only an administrator can change an administrator, sign \
                 them out or remove their devices"
                    .into(),
            ));
        }
        Ok(())
    }

    /// Whoever has no session any more does not hold a channel either.
    async fn leave_channels(
        &self,
        tx: &AuthTransaction,
        user_id: Uuid,
    ) -> Result<(), UserAdminError> {
        let mut guard = tx.lock().await;
        let tx = guard.as_mut().expect("active account transaction");
        PostgresChannelRepository::new(self.pool.clone())
            .release_user_in_transaction(tx.transaction_mut(), user_id)
            .await?;
        Ok(())
    }

    /// Lets an account see other libraries. Returns that for the record.
    async fn see(
        tx: &AuthTransaction,
        user_id: Uuid,
        by: Uuid,
        access: &LibraryAccess,
    ) -> Result<Option<Change>, UserAdminError> {
        let mut guard = tx.lock().await;
        let connection =
            &mut **guard.as_mut().expect("active account transaction");
        let (_, change) = PostgresContentAccessRepository::set_access(
            connection, user_id, by, None, access,
        )
        .await?;
        Ok(change)
    }

    /// What somebody who only adds accounts lets them see.
    async fn passed_on(
        tx: &AuthTransaction,
        by: Uuid,
    ) -> Result<LibraryAccess, UserAdminError> {
        let mut guard = tx.lock().await;
        let connection =
            &mut **guard.as_mut().expect("active account transaction");
        Ok(PostgresContentAccessRepository::passed_on(connection, by).await?)
    }

    /// Set only the auto-login preference. The row is re-read under the
    /// account lock, so a concurrent deactivation or profile edit is kept
    /// instead of being overwritten from a copy loaded earlier.
    pub async fn set_auto_login_enabled(
        &self,
        user_id: Uuid,
        enabled: bool,
    ) -> Result<(), UserAdminError> {
        let (service, tx) = self.begin_operation(Some(user_id)).await?;
        let mut user = service
            .users
            .get_user_by_id(user_id)
            .await?
            .ok_or(UserAdminError::UserNotFound)?;
        if user.preferences.auto_login_enabled != enabled {
            user.preferences.auto_login_enabled = enabled;
            service.users.update_user(&user).await?;
        }
        Self::commit(tx).await?;
        Ok(())
    }

    /// Change subtitle intent under the same account lock as other writers.
    /// Patch only this JSON object, preserving unrelated and future fields.
    pub async fn set_subtitle_mode(
        &self,
        user_id: Uuid,
        mode: crate::api::types::playback_defaults::SubtitleMode,
    ) -> Result<(), UserAdminError> {
        let (_, tx) = self.begin_operation(Some(user_id)).await?;
        {
            let mut guard = tx.lock().await;
            let connection =
                &mut **guard.as_mut().expect("active account transaction");
            let patch = serde_json::json!({"mode": mode, "enabled_by_default": mode == crate::api::types::playback_defaults::SubtitleMode::On});
            sqlx::query!("UPDATE users SET preferences = jsonb_set(preferences, '{subtitle_preferences}', COALESCE(preferences->'subtitle_preferences', '{}'::jsonb) || $2::jsonb, true), updated_at = NOW() WHERE id = $1", user_id, patch)
                .execute(&mut *connection).await.map_err(MediaError::from)?;
        }
        Self::commit(tx).await?;
        Ok(())
    }

    /// Changes how the apps of an account look, and nothing else. Somebody chose
    /// it so many seconds ago. If they chose another one later, that one stays.
    /// Returns the one that counts.
    pub async fn set_look(
        &self,
        user_id: Uuid,
        look: serde_json::Value,
        seconds_ago: u64,
    ) -> Result<serde_json::Value, UserAdminError> {
        let (_, tx) = self.begin_operation(Some(user_id)).await?;
        let now = Utc::now().timestamp();
        let at = now.saturating_sub_unsigned(seconds_ago).max(0);
        let kept = {
            let mut guard = tx.lock().await;
            let connection =
                &mut **guard.as_mut().expect("active account transaction");
            // A time in the future came from a clock that was wrong.
            sqlx::query_scalar!(r#"UPDATE users SET preferences = jsonb_set(preferences, '{look}', CASE WHEN (preferences #>> '{look,at}')::bigint BETWEEN $3::bigint + 1 AND $4::bigint THEN preferences->'look' ELSE $2::jsonb || jsonb_build_object('at', $3::bigint) END, true), updated_at = NOW() WHERE id = $1 RETURNING preferences->'look' AS "look!""#, user_id, look, at, now)
                .fetch_one(&mut *connection).await.map_err(MediaError::from)?
        };
        Self::commit(tx).await?;
        Ok(kept)
    }

    async fn record(
        tx: &AuthTransaction,
        author: &Author,
        change: impl Into<Option<Change>>,
    ) -> Result<(), UserAdminError> {
        let mut guard = tx.lock().await;
        let connection =
            &mut **guard.as_mut().expect("active account transaction");
        author.record(connection, change).await?;
        Ok(())
    }

    pub async fn list_users(
        &self,
        options: ListUsersOptions,
    ) -> Result<PaginatedUsers, UserAdminError> {
        let mut users = self
            .users
            .get_all_users()
            .await
            .map_err(UserAdminError::from)?;

        if !options.include_inactive {
            users.retain(|user| user.is_active);
        }

        if let Some(search) = &options.search {
            let term = search.to_lowercase();
            users.retain(|user| {
                user.username.to_lowercase().contains(&term)
                    || user.display_name.to_lowercase().contains(&term)
            });
        }

        if let Some(role) = &options.role {
            let ids = self.rbac.get_users_with_role(role).await?;
            users.retain(|user| ids.contains(&user.id));
        }
        let total = users.len();
        users.sort_by(|a, b| {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
                .then_with(|| {
                    a.username.to_lowercase().cmp(&b.username.to_lowercase())
                })
        });

        let limit = options.limit.unwrap_or(50).clamp(1, 1_000) as usize;
        let offset =
            cmp::min(options.offset.unwrap_or(0).max(0) as usize, total);

        let paged = users
            .into_iter()
            .skip(offset)
            .take(limit)
            .collect::<Vec<_>>();

        let records = self.decorate_users(paged, options.role.clone()).await?;

        Ok(PaginatedUsers {
            total,
            limit,
            offset,
            users: records,
        })
    }

    async fn create_user_inner(
        &self,
        command: CreateUserCommand,
    ) -> Result<UserAdminRecord, UserAdminError> {
        Self::validate_username(&command.username)?;
        Self::validate_display_name(&command.display_name)?;
        // Signing in looks for the name like this, whatever was typed.
        let username = command.username.trim().to_lowercase();

        if self
            .users
            .get_user_by_username(&username)
            .await
            .map_err(UserAdminError::from)?
            .is_some()
        {
            return Err(UserAdminError::UsernameExists);
        }

        let security_settings = self
            .security
            .get_settings()
            .await
            .map_err(UserAdminError::from)?;

        let role_map = self
            .map_role_ids(&command.role_ids)
            .await
            .map_err(UserAdminError::from)?;

        let is_admin = role_map.values().any(|role| role.name == "admin");
        if is_admin && let Some(actor) = command.created_by {
            self.require_administrator(actor).await?;
        }
        let policy = if is_admin {
            security_settings.admin_password_policy
        } else {
            security_settings.user_password_policy
        };

        Self::validate_password(&command.password, &policy)?;

        let password_hash = self
            .crypto
            .hash_password(&command.password)
            .map_err(|err| UserAdminError::Internal(err.to_string()))?;

        let now = Utc::now();
        let user = User {
            id: Uuid::now_v7(),
            username,
            display_name: command.display_name,
            avatar_url: command.avatar_url.filter(|v| !v.trim().is_empty()),
            created_at: now,
            updated_at: now,
            last_login: None,
            is_active: command.is_active,
            email: command.email.filter(|v| !v.trim().is_empty()),
            preferences: Default::default(),
        };

        self.users
            .create_user_with_password(&user, &password_hash)
            .await
            .map_err(UserAdminError::from)?;

        let mut assigned_roles = Vec::new();
        if command.role_ids.is_empty() {
            if let Some(default_role) = self
                .find_role_by_name("user")
                .await
                .map_err(UserAdminError::from)?
            {
                self.rbac
                    .assign_user_role(
                        user.id,
                        default_role.id,
                        command.created_by.unwrap_or(user.id),
                    )
                    .await
                    .map_err(UserAdminError::from)?;
                assigned_roles.push(default_role);
            }
        } else {
            for role in role_map.values() {
                self.rbac
                    .assign_user_role(
                        user.id,
                        role.id,
                        command.created_by.unwrap_or(user.id),
                    )
                    .await
                    .map_err(UserAdminError::from)?;
                assigned_roles.push(role.clone());
            }
        }

        Ok(UserAdminRecord {
            user,
            roles: assigned_roles,
            session_count: 0,
        })
    }

    async fn update_user_inner(
        &self,
        user_id: Uuid,
        command: UpdateUserCommand,
    ) -> Result<(UserAdminRecord, Option<Change>), UserAdminError> {
        let mut user = self
            .users
            .get_user_by_id(user_id)
            .await
            .map_err(UserAdminError::from)?
            .ok_or(UserAdminError::UserNotFound)?;

        let current_permissions =
            self.rbac.get_user_permissions(user_id).await?;
        let mut before = account(&user, &current_permissions.roles);
        let desired_roles = if let Some(ids) = &command.role_ids {
            Some(self.map_role_ids(ids).await?)
        } else {
            None
        };
        let remains_admin = desired_roles
            .as_ref()
            .map_or(current_permissions.has_role("admin"), |roles| {
                roles.values().any(|r| r.name == "admin")
            });
        if remains_admin != current_permissions.has_role("admin") {
            self.require_administrator(command.updated_by).await?;
        }
        if command.updated_by == user_id {
            if command.is_active == Some(false) {
                return Err(UserAdminError::Validation(
                    "You cannot switch your own account off".into(),
                ));
            }
            let loses = |role: &Role| {
                let kept = desired_roles.as_ref();
                kept.is_some_and(|kept| !kept.contains_key(&role.id))
            };
            if current_permissions.roles.iter().any(loses) {
                return Err(UserAdminError::Validation(
                    "You cannot take a role away from yourself".into(),
                ));
            }
        }
        if current_permissions.has_role("admin")
            && (!remains_admin || command.is_active == Some(false))
            && !self.rbac.another_administrator_can_sign_in(user_id).await?
        {
            return Err(UserAdminError::Conflict(
                "This is the last administrator who can sign in. Make \
                 somebody else an administrator first"
                    .into(),
            ));
        }
        if let Some(change) = &command.password_change {
            if change.user_id != user_id {
                return Err(UserAdminError::Validation(
                    "Password target must match the edited account".into(),
                ));
            }
            if let PasswordChangeActor::AdminInitiated { admin_user_id } =
                change.actor
            {
                if !self.rbac.user_has_role(admin_user_id, "admin").await? {
                    return Err(UserAdminError::PermissionDenied(
                        "Administrator role required to reset a password"
                            .into(),
                    ));
                }
            }
            let settings = self.security.get_settings().await?;
            let policy = if remains_admin {
                settings.admin_password_policy
            } else {
                settings.user_password_policy
            };
            Self::validate_password(&change.new_password, &policy)?;
        }

        if let Some(display_name) = command.display_name {
            Self::validate_display_name(&display_name)?;
            user.display_name = display_name;
        }
        if let Some(email) = command.email {
            user.email = (!email.trim().is_empty()).then_some(email);
        }
        if let Some(avatar) = command.avatar_url {
            user.avatar_url = (!avatar.trim().is_empty()).then_some(avatar);
        }
        if let Some(active) = command.is_active {
            user.is_active = active;
        }
        user.updated_at = Utc::now();

        self.users
            .update_user(&user)
            .await
            .map_err(UserAdminError::from)?;

        let mut current_permissions = self
            .rbac
            .get_user_permissions(user_id)
            .await
            .map_err(UserAdminError::from)?;

        if let Some(desired_roles) = desired_roles {
            let desired_ids: Vec<Uuid> =
                desired_roles.keys().copied().collect();

            for role in &current_permissions.roles {
                if !desired_ids.contains(&role.id) {
                    self.rbac
                        .remove_user_role(user_id, role.id)
                        .await
                        .map_err(UserAdminError::from)?;
                }
            }

            for (role_id, _) in desired_roles {
                if !current_permissions.roles.iter().any(|r| r.id == role_id) {
                    self.rbac
                        .assign_user_role(user_id, role_id, command.updated_by)
                        .await
                        .map_err(UserAdminError::from)?;
                }
            }

            current_permissions = self
                .rbac
                .get_user_permissions(user_id)
                .await
                .map_err(UserAdminError::from)?;
        }

        let new_password = command.password_change.is_some();
        if let Some(change) = command.password_change {
            self.auth.change_password(change).await?;
        }
        if command.is_active == Some(false) {
            self.auth
                .revoke_all_sessions_for_user(
                    user_id,
                    RevocationReason::AccountDeactivated,
                )
                .await?;
        }
        // Return the stored timestamp and fields rather than the pre-write draft.
        let user = self
            .users
            .get_user_by_id(user_id)
            .await?
            .ok_or(UserAdminError::UserNotFound)?;

        let session_count = self
            .auth
            .list_sessions_for_user(user_id)
            .await
            .map_err(UserAdminError::from)?
            .len();

        let mut after = account(&user, &current_permissions.roles);
        if new_password {
            before["new_password"] = false.into();
            after["new_password"] = true.into();
        }
        let change = Change::edit(
            "user.update",
            Target::user(user.id, &user.username),
            before,
            after,
            |fields| match fields {
                "active" if user.is_active => {
                    format!("Activated the account {}", user.username)
                }
                "active" => {
                    format!("Deactivated the account {}", user.username)
                }
                _ => format!("Changed the account {}: {fields}", user.username),
            },
        );
        let record = UserAdminRecord {
            user,
            roles: current_permissions.roles,
            session_count,
        };
        Ok((record, change))
    }

    /// Otherwise whoever may assign roles could take every other right too.
    async fn require_administrator(
        &self,
        actor: Uuid,
    ) -> Result<(), UserAdminError> {
        if self.rbac.user_has_role(actor, "admin").await? {
            return Ok(());
        }
        Err(UserAdminError::PermissionDenied(
            "Only an administrator can give or take the administrator role"
                .into(),
        ))
    }

    pub async fn delete_user(
        &self,
        command: DeleteUserCommand,
    ) -> Result<(), UserAdminError> {
        if command.user_id == command.deleted_by {
            return Err(UserAdminError::Validation(
                "Cannot delete your own account".into(),
            ));
        }
        let author = self.author.with_account(Some(command.deleted_by));
        let (service, tx) = self.begin_operation(Some(command.user_id)).await?;
        let user = service
            .users
            .get_user_by_id(command.user_id)
            .await?
            .ok_or(UserAdminError::UserNotFound)?;
        let permissions =
            service.rbac.get_user_permissions(command.user_id).await?;
        if permissions.has_role("admin") {
            return Err(UserAdminError::PermissionDenied(
                "Remove the administrator role before deleting this account"
                    .into(),
            ));
        }
        if Self::has_private_library(&tx, user.id).await? {
            return Err(UserAdminError::Conflict(
                "This account owns a private library and cannot be deleted. \
                 Switch it off instead"
                    .into(),
            ));
        }
        service
            .users
            .delete_user_atomic(command.user_id, false)
            .await?;
        let change = Change::new(
            "user.delete",
            Target::user(user.id, &user.username),
            format!("Deleted the account {}", user.username),
        )
        .before(account(&user, &permissions.roles));
        Self::record(&tx, &author, change).await?;
        Self::commit(tx).await?;
        Ok(())
    }

    async fn has_private_library(
        tx: &AuthTransaction,
        user_id: Uuid,
    ) -> Result<bool, UserAdminError> {
        let mut guard = tx.lock().await;
        let connection =
            &mut **guard.as_mut().expect("active account transaction");
        let one = sqlx::query_scalar!(
            r#"SELECT EXISTS (
                   SELECT 1 FROM libraries WHERE private_owner_id = $1
               ) AS "one!""#,
            user_id
        );
        let one = one.fetch_one(connection).await;
        Ok(one.map_err(MediaError::from)?)
    }

    pub async fn needs_initial_setup(&self) -> Result<bool, UserAdminError> {
        let users = self
            .users
            .get_all_users()
            .await
            .map_err(UserAdminError::from)?;

        if users.is_empty() {
            return Ok(true);
        }

        for user in users {
            let permissions = self
                .rbac
                .get_user_permissions(user.id)
                .await
                .map_err(UserAdminError::from)?;
            if permissions.has_role("admin") {
                return Ok(false);
            }
        }

        Ok(true)
    }

    fn describe_policy_failures(failures: &[PasswordPolicyRule]) -> String {
        failures
            .iter()
            .map(|rule| rule.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn validate_display_name(name: &str) -> Result<(), UserAdminError> {
        if name.trim().is_empty() || name.len() > 100 {
            return Err(UserAdminError::Validation(
                "Display name must contain 1 to 100 bytes".into(),
            ));
        }
        Ok(())
    }

    pub fn validate_username(username: &str) -> Result<(), UserAdminError> {
        let username = username.trim();

        if username.is_empty() {
            return Err(UserAdminError::Validation(
                "Username cannot be empty".to_string(),
            ));
        }

        if username.len() < 3 {
            return Err(UserAdminError::Validation(
                "Username must be at least 3 characters".to_string(),
            ));
        }

        if username.len() > 32 {
            return Err(UserAdminError::Validation(
                "Username cannot exceed 32 characters".to_string(),
            ));
        }

        if !username
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
        {
            return Err(UserAdminError::Validation(
                "Username can only contain letters, numbers, underscores, and hyphens".to_string(),
            ));
        }

        let reserved = ["admin", "root", "system", "api", "setup"];
        if reserved.contains(&username.to_lowercase().as_str()) {
            return Err(UserAdminError::Validation(
                "This username is reserved".to_string(),
            ));
        }

        Ok(())
    }

    pub fn validate_password(
        password: &str,
        policy: &PasswordPolicy,
    ) -> Result<(), UserAdminError> {
        if password.len() > 128 {
            return Err(UserAdminError::Validation(
                "Password cannot exceed 128 characters".to_string(),
            ));
        }

        let PasswordPolicyCheck { failures } = policy.check(password);
        if policy.enforce && !failures.is_empty() {
            return Err(UserAdminError::Validation(format!(
                "Password does not meet the required policy: {}",
                Self::describe_policy_failures(&failures)
            )));
        }

        if policy.enforce
            && policy.min_length > 0
            && password.len() < policy.min_length as usize
        {
            return Err(UserAdminError::Validation(format!(
                "Password must be at least {} characters",
                policy.min_length
            )));
        }

        Ok(())
    }

    async fn decorate_users(
        &self,
        users: Vec<User>,
        role_filter: Option<String>,
    ) -> Result<Vec<UserAdminRecord>, UserAdminError> {
        let mut records = Vec::with_capacity(users.len());

        for user in users {
            let permissions = self
                .rbac
                .get_user_permissions(user.id)
                .await
                .map_err(UserAdminError::from)?;

            if let Some(role_name) = &role_filter
                && !permissions.has_role(role_name)
            {
                continue;
            }

            let session_count = self
                .auth
                .list_sessions_for_user(user.id)
                .await
                .map_err(UserAdminError::from)?
                .len();

            records.push(UserAdminRecord {
                user,
                roles: permissions.roles,
                session_count,
            });
        }

        Ok(records)
    }

    async fn map_role_ids(
        &self,
        role_ids: &[Uuid],
    ) -> CoreResult<std::collections::HashMap<Uuid, Role>> {
        if role_ids.is_empty() {
            return Ok(Default::default());
        }

        let all_roles = self.rbac.get_all_roles().await?;
        let mut map = std::collections::HashMap::new();
        for role_id in role_ids {
            let role = all_roles
                .iter()
                .find(|role| &role.id == role_id)
                .cloned()
                .ok_or_else(|| {
                    MediaError::Conflict(format!(
                        "Role {role_id} does not exist"
                    ))
                })?;
            map.insert(*role_id, role);
        }
        Ok(map)
    }

    async fn find_role_by_name(&self, name: &str) -> CoreResult<Option<Role>> {
        let roles = self.rbac.get_all_roles().await?;
        Ok(roles.into_iter().find(|role| role.name == name))
    }
}

/// An account as the record of changes shows it.
fn account(user: &User, roles: &[Role]) -> Value {
    let mut roles: Vec<_> = roles.iter().map(|role| &role.name).collect();
    roles.sort();
    json!({
        "display_name": user.display_name,
        "email": user.email,
        "avatar_url": user.avatar_url,
        "active": user.is_active,
        "roles": roles,
    })
}

#[derive(Debug, Clone, Default)]
pub struct ListUsersOptions {
    pub search: Option<String>,
    pub role: Option<String>,
    pub include_inactive: bool,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct PaginatedUsers {
    pub total: usize,
    pub limit: usize,
    pub offset: usize,
    pub users: Vec<UserAdminRecord>,
}

#[derive(Debug, Clone)]
pub struct UserAdminRecord {
    pub user: User,
    pub roles: Vec<Role>,
    pub session_count: usize,
}

#[derive(Debug, Clone)]
pub struct CreateUserCommand {
    pub username: String,
    pub display_name: String,
    pub password: String,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    pub role_ids: Vec<Uuid>,
    pub is_active: bool,
    pub created_by: Option<Uuid>,
}

impl Default for CreateUserCommand {
    fn default() -> Self {
        Self {
            username: String::new(),
            display_name: String::new(),
            password: String::new(),
            email: None,
            avatar_url: None,
            role_ids: Vec::new(),
            is_active: true,
            created_by: None,
        }
    }
}

/// What an account may see and do besides what its roles say. Whatever is left
/// out stays as it is.
#[derive(Debug, Clone, Default)]
pub struct AccountRights {
    pub libraries: Option<LibraryAccess>,
    pub exceptions: Option<Vec<PermissionException>>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateUserCommand {
    pub display_name: Option<String>,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    pub is_active: Option<bool>,
    pub role_ids: Option<Vec<Uuid>>,
    pub updated_by: Uuid,
    pub password_change: Option<PasswordChangeRequest>,
}

#[derive(Debug, Clone)]
pub struct DeleteUserCommand {
    pub user_id: Uuid,
    pub deleted_by: Uuid,
    pub check_admin: bool,
}

#[derive(Debug, Error)]
pub enum UserAdminError {
    #[error("user not found")]
    UserNotFound,
    #[error("device not found")]
    DeviceNotFound,
    #[error("username already exists")]
    UsernameExists,
    #[error("email already in use")]
    EmailExists,
    #[error("validation error: {0}")]
    Validation(String),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("internal error: {0}")]
    Internal(String),
}

impl From<MediaError> for UserAdminError {
    fn from(err: MediaError) -> Self {
        match err {
            MediaError::NotFound(_) => UserAdminError::UserNotFound,
            MediaError::Conflict(message) => {
                if message.to_lowercase().contains("username") {
                    UserAdminError::UsernameExists
                } else if message.to_lowercase().contains("email") {
                    UserAdminError::EmailExists
                } else {
                    UserAdminError::Conflict(message)
                }
            }
            MediaError::InvalidMedia(message) => {
                UserAdminError::Validation(message)
            }
            other => UserAdminError::Internal(other.to_string()),
        }
    }
}

impl From<AuthenticationError> for UserAdminError {
    fn from(err: AuthenticationError) -> Self {
        match err {
            AuthenticationError::InvalidCredentials
            | AuthenticationError::SecondFactorRequired
            | AuthenticationError::InvalidPin
            | AuthenticationError::DeviceNotTrusted
            | AuthenticationError::TooManyFailedAttempts
            | AuthenticationError::SessionExpired => {
                UserAdminError::PermissionDenied(err.to_string())
            }
            AuthenticationError::UserNotFound => UserAdminError::UserNotFound,
            AuthenticationError::DeviceNotFound => {
                UserAdminError::DeviceNotFound
            }
            AuthenticationError::DatabaseError(inner) => {
                UserAdminError::Internal(inner.to_string())
            }
        }
    }
}
