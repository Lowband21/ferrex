//! A password check, code consumption and token issuance belong to one
//! transaction. The same account lock serializes factor and identity changes
//! with session issuance, revocation and password resets.
use super::{
    AuthEventContext, AuthenticationError as Error, AuthenticationService,
    RevocationReason, SessionScope, SignIn,
    device_management::DeviceRegistry,
    map_user_auth_error,
    transaction::{commit, record},
};
use crate::domain::{
    server_changes::{Author, Change},
    users::auth::{
        domain::aggregates::UserAuthentication,
        infrastructure::repositories::connection::AuthTransaction,
    },
};
use chrono::Utc;
use sqlx::PgPool;
use std::fmt;
use uuid::Uuid;

type Result<T> = std::result::Result<T, Error>;

/// Valid only while this particular identity link still exists.
pub struct OpenIdGrant {
    pub(crate) account: Uuid,
    pub(crate) link: Uuid,
}

impl OpenIdGrant {
    /// Re-verifying an already selected account must not register trust on a
    /// different one, even if the browser was signed into another profile.
    pub fn matches_account(&self, expected: Uuid) -> bool {
        self.account == expected
    }
}

impl fmt::Debug for OpenIdGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OpenIdGrant(..)")
    }
}

/// A signed-in person. Neither a playback session nor an API key suffices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SecurityActor {
    pub account: Uuid,
    pub session: Uuid,
}

/// Non-secret information for the signed-in account only.
#[derive(Debug, serde::Serialize)]
pub struct AccountSecurity {
    pub has_password: bool,
    pub two_factor: bool,
    pub recovery_codes_left: i32,
    pub linked_issuer: Option<String>,
}

/// The provider identity always comes from a verified ID token.
pub enum SecurityChange<'a> {
    Enable {
        ticket: &'a str,
        first_code: &'a str,
    },
    Disable,
    ReplaceCodes,
    Link {
        issuer: &'a str,
        subject: &'a str,
    },
    Unlink,
}

impl fmt::Debug for SecurityChange<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecurityChange(..)")
    }
}

async fn clear_factor(db: &mut sqlx::PgConnection, id: Uuid) -> Result<()> {
    sqlx::query!(
        "UPDATE user_credentials SET totp_secret = NULL, totp_last_step = NULL,
         recovery_hashes = '{}' WHERE user_id = $1",
        id
    )
    .execute(db)
    .await
    .map_err(anyhow::Error::from)?;
    Ok(())
}

impl AuthenticationService {
    fn security_pool(&self) -> Result<&PgPool> {
        self.transaction_pool.as_ref().ok_or_else(|| {
            anyhow::anyhow!("account security requires transactions").into()
        })
    }

    /// Reject mismatched or retired identities even if a player still has
    /// a short-lived grant from a previously successful browser sign-in.
    pub(super) async fn begin_sign_in(
        &self,
        proof: SignIn<'_>,
    ) -> Result<(Self, AuthTransaction, Uuid)> {
        let account = match &proof {
            SignIn::Password { username, .. } => self
                .user_repo
                .find_by_username(username)
                .await?
                .ok_or(Error::InvalidCredentials)?
                .user_id(),
            SignIn::OpenId(grant) => grant.account,
        };
        let (service, tx) = self.begin_user_transaction(account).await?;
        let mut user = service
            .user_repo
            .find_by_id(account)
            .await?
            .ok_or(Error::InvalidCredentials)?;
        match proof {
            SignIn::Password {
                username,
                password,
                code,
            } => {
                if user.username() != username.trim().to_lowercase() {
                    return Err(Error::InvalidCredentials);
                }
                service.verify_local(&tx, &mut user, password, code).await?;
            }
            SignIn::OpenId(grant) => {
                user.ensure_available().map_err(map_user_auth_error)?;
                let link = {
                    let mut guard = tx.lock().await;
                    let db = guard.as_mut().expect("active auth transaction");
                    sqlx::query_scalar!("SELECT oidc_link FROM user_credentials WHERE user_id = $1", account)
                        .fetch_one(&mut **db).await.map_err(anyhow::Error::from)?
                };
                if link != Some(grant.link) {
                    return Err(Error::InvalidCredentials);
                }
                // MFA for a federated login is the provider's responsibility.
                user.provider_authenticated();
                service.user_repo.save(&user).await?;
            }
        }
        Ok((service, tx, account))
    }

    /// Only failed attempts are committed here. A successful verification
    /// remains provisional until its session or account change commits.
    async fn verify_local(
        &self,
        tx: &AuthTransaction,
        user: &mut UserAuthentication,
        password: &str,
        code: Option<&str>,
    ) -> Result<()> {
        let result = match user.check_password(password, &self.crypto) {
            Ok(rehash) => {
                if user.has_authenticator() {
                    let code = code
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or(Error::SecondFactorRequired)?;
                    if !self.consume_factor(tx, user.user_id(), code).await? {
                        user.failed_sign_in(
                            "Invalid authenticator or recovery code",
                        );
                        Err(Error::InvalidCredentials)
                    } else {
                        Ok(rehash)
                    }
                } else {
                    Ok(rehash)
                }
            }
            Err(error) => Err(map_user_auth_error(error)),
        };
        if let Ok(rehash) = result {
            user.finish_password(password, &self.crypto, rehash);
        }
        let events = user.take_events();
        self.user_repo.save(user).await?;
        self.publish_events(events, AuthEventContext::default())
            .await?;
        if let Err(error) = result {
            commit(tx.clone()).await?;
            return Err(error);
        }
        Ok(())
    }

    async fn consume_factor(
        &self,
        tx: &AuthTransaction,
        user: Uuid,
        code: &str,
    ) -> Result<bool> {
        let mut guard = tx.lock().await;
        let db = guard.as_mut().expect("active auth transaction");
        let row = sqlx::query!(
            "SELECT totp_secret, totp_last_step, recovery_hashes
             FROM user_credentials WHERE user_id = $1 FOR UPDATE",
            user
        )
        .fetch_one(&mut **db)
        .await
        .map_err(anyhow::Error::from)?;
        let (Some(secret), Some(mut step)) =
            (row.totp_secret, row.totp_last_step)
        else {
            return Err(Error::InvalidCredentials);
        };
        let mut hashes = row.recovery_hashes;
        if !self.crypto.use_recovery_code(user, code, &mut hashes) {
            let Some(used) = self.crypto.authenticate_code(
                user,
                &secret,
                code,
                Utc::now().timestamp(),
                step,
            )?
            else {
                return Ok(false);
            };
            step = used;
        }
        sqlx::query!(
            "UPDATE user_credentials SET totp_last_step = $2, recovery_hashes = $3 WHERE user_id = $1",
            user, step, &hashes
        ).execute(&mut **db).await.map_err(anyhow::Error::from)?;
        Ok(true)
    }

    async fn check_security_actor(&self, actor: SecurityActor) -> Result<()> {
        let session = self
            .session_store
            .find_by_id(actor.session)
            .await?
            .ok_or(Error::SessionExpired)?;
        if session.user_id != actor.account
            || session.scope != SessionScope::Full
            || session.revoked
            || session.expires_at <= Utc::now()
        {
            return Err(Error::SessionExpired);
        }
        Ok(())
    }

    /// What this person can manage, without returning the secret or subject.
    pub async fn account_security(
        &self,
        actor: SecurityActor,
    ) -> Result<AccountSecurity> {
        self.check_security_actor(actor).await?;
        sqlx::query_as!(
            AccountSecurity,
            r#"SELECT password_hash <> '!' AS "has_password!",
                      totp_secret IS NOT NULL AS "two_factor!",
                      cardinality(recovery_hashes) AS "recovery_codes_left!",
                      oidc_issuer AS linked_issuer
               FROM user_credentials WHERE user_id = $1"#,
            actor.account
        )
        .fetch_one(self.security_pool()?)
        .await
        .map_err(|e| anyhow::Error::from(e).into())
    }

    /// Starting, abandoning or repeating setup never changes login policy.
    pub async fn start_authenticator(
        &self,
        actor: SecurityActor,
    ) -> Result<(String, String)> {
        let status = self.account_security(actor).await?;
        if !status.has_password || status.two_factor {
            return Err(Error::InvalidCredentials);
        }
        Ok(self.crypto.start_authenticator(
            actor.account,
            actor.session,
            Utc::now().timestamp(),
        )?)
    }

    async fn revoke_access(
        &self,
        pool: &PgPool,
        tx: &AuthTransaction,
        id: Uuid,
        action: &str,
    ) -> Result<()> {
        DeviceRegistry::new(pool, tx, self)
            .revoke_all(id, action)
            .await?;
        self.revoke_all_sessions_for_user_inner(
            id,
            RevocationReason::DeviceRevoked,
        )
        .await
    }

    /// Local operator recovery. Deliberately has no HTTP equivalent. The
    /// account lock covers the audit record, revocation and removal together.
    pub async fn reset_authenticator_from_command_line(
        &self,
        username: &str,
    ) -> Result<bool> {
        let pool = self.security_pool()?;
        let id = self
            .user_repo
            .find_by_username(username)
            .await?
            .ok_or(Error::UserNotFound)?
            .user_id();
        let (service, tx) = self.begin_user_transaction(id).await?;
        let user = service
            .user_repo
            .find_by_id(id)
            .await?
            .ok_or(Error::UserNotFound)?;
        if user.username() != username.trim().to_lowercase() {
            return Err(Error::UserNotFound);
        }
        if !user.has_authenticator() {
            return Ok(false);
        }
        {
            let mut guard = tx.lock().await;
            clear_factor(guard.as_mut().expect("active auth transaction"), id)
                .await?;
        }
        let author = Author {
            name: Some("The command line".into()),
            ..Default::default()
        };
        let action = "user.totp_reset";
        service.revoke_access(pool, &tx, id, action).await?;
        record(&tx, &author, id, |target| {
            let words = format!(
                "Reset two-factor authentication for {}",
                target.name()
            );
            Change::new(action, target, words)
        })
        .await?;
        commit(tx).await?;
        Ok(true)
    }

    /// Requires both a live full session and proof of the current local
    /// credentials. A session observed before revocation cannot race a change.
    pub async fn change_security(
        &self,
        actor: SecurityActor,
        author: &Author,
        password: &str,
        code: Option<&str>,
        change: SecurityChange<'_>,
    ) -> Result<Vec<String>> {
        let id = actor.account;
        let pool = self.security_pool()?;
        let (service, tx) = self.begin_user_transaction(id).await?;
        service.check_security_actor(actor).await?;
        let mut user = service
            .user_repo
            .find_by_id(id)
            .await?
            .ok_or(Error::InvalidCredentials)?;
        service.verify_local(&tx, &mut user, password, code).await?;
        let mut codes = vec![];
        let (action, description, revoke) = {
            let mut guard = tx.lock().await;
            let db = guard.as_mut().expect("active auth transaction");
            match change {
                SecurityChange::Enable { ticket, first_code }
                    if !user.has_authenticator() =>
                {
                    let (secret, step) = self
                        .crypto
                        .confirm_authenticator(
                            id,
                            actor.session,
                            ticket,
                            first_code.trim(),
                            Utc::now().timestamp(),
                        )?
                        .ok_or(Error::InvalidCredentials)?;
                    let (fresh, hashes) = self.crypto.recovery_codes(id)?;
                    sqlx::query!(
                        "UPDATE user_credentials SET totp_secret = $2, totp_last_step = $3,
                            recovery_hashes = $4 WHERE user_id = $1",
                        id, &secret, step, &hashes
                    ).execute(&mut **db).await.map_err(anyhow::Error::from)?;
                    codes = fresh;
                    (
                        "user.totp_enable",
                        "Enabled two-factor authentication",
                        true,
                    )
                }
                SecurityChange::Disable if user.has_authenticator() => {
                    clear_factor(db, id).await?;
                    (
                        "user.totp_disable",
                        "Disabled two-factor authentication",
                        true,
                    )
                }
                SecurityChange::ReplaceCodes if user.has_authenticator() => {
                    let (fresh, hashes) = self.crypto.recovery_codes(id)?;
                    sqlx::query!(
                        "UPDATE user_credentials SET recovery_hashes = $2 WHERE user_id = $1",
                        id, &hashes
                    ).execute(&mut **db).await.map_err(anyhow::Error::from)?;
                    codes = fresh;
                    ("user.recovery_replace", "Replaced recovery codes", false)
                }
                SecurityChange::Link { issuer, subject } => {
                    let result = sqlx::query!(
                        "UPDATE user_credentials SET oidc_issuer = $2, oidc_subject = $3, oidc_link = $4
                         WHERE user_id = $1 AND oidc_link IS NULL",
                        id, issuer, subject, Uuid::new_v4()
                    ).execute(&mut **db).await;
                    match result {
                        Ok(row) if row.rows_affected() == 1 => (),
                        Err(e)
                            if !e
                                .as_database_error()
                                .is_some_and(|e| e.is_unique_violation()) =>
                        {
                            return Err(anyhow::Error::from(e).into());
                        }
                        _ => return Err(Error::InvalidCredentials),
                    }
                    ("user.oidc_link", "Linked an OpenID identity", false)
                }
                SecurityChange::Unlink => {
                    let result = sqlx::query!(
                        "UPDATE user_credentials SET oidc_issuer = NULL, oidc_subject = NULL, oidc_link = NULL
                         WHERE user_id = $1 AND oidc_link IS NOT NULL", id
                    ).execute(&mut **db).await.map_err(anyhow::Error::from)?;
                    if result.rows_affected() != 1 {
                        return Err(Error::InvalidCredentials);
                    }
                    ("user.oidc_unlink", "Unlinked an OpenID identity", true)
                }
                _ => return Err(Error::InvalidCredentials),
            }
        };
        if revoke {
            service.revoke_access(pool, &tx, id, action).await?;
        }
        record(&tx, author, id, |user| {
            Change::new(action, user, description)
        })
        .await?;
        commit(tx).await?;
        Ok(codes)
    }
}
