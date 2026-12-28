//! The complete credential, including its binding, is hashed in auth_sessions.
//! Editing a media or parent ID therefore invalidates the secret. No new token
//! database or signing key is needed, and ordinary revocation remains authoritative.
//!
//! One native playback grant is one `auth_sessions` row. Its secret is derived
//! from the login token that authorized the ticket request, the grant's row id
//! and its binding, so only a holder of that login can reproduce it, and the
//! database alone cannot. Asking for a ticket again with the same login, for
//! the same media, while the grant is live returns the same value and slides
//! its expiry five minutes forward (never past the login's own expiry). A
//! player that already holds the cookie therefore keeps playing the same item.
//! A grant that lapsed or was revoked is never extended: the next ticket is a
//! new grant with a new value, and the old value stays dead.
use super::*;
use crate::domain::users::auth::domain::repositories::PlaybackGrantRecord;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use sha2::Sha256;

const PREFIX: &str = "fp1.";
/// Domain separation from every other HMAC use of a login token or the
/// server's token key.
const GRANT_DERIVATION: &[u8] = b"ferrex/native-playback-grant/v1";

/// How far one ticket request moves a grant's expiry.
fn grant_window() -> Duration {
    Duration::minutes(5)
}

pub struct PlaybackCredential {
    pub value: String,
    pub expires_at: DateTime<Utc>,
}

impl fmt::Debug for PlaybackCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlaybackCredential")
            .field("value", &"[REDACTED]")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// `fp1.{media}.{parent}.{secret}`, where the secret is
/// HMAC-SHA256(login token, domain || grant || media || parent) in unpadded
/// base64url: 43 characters, the same shape as a random session token.
fn grant_value(
    login_token: &str,
    grant: Uuid,
    media: Uuid,
    parent: Uuid,
) -> String {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(login_token.as_bytes())
        .expect("HMAC-SHA256 accepts a key of any length");
    mac.update(GRANT_DERIVATION);
    mac.update(grant.as_bytes());
    mac.update(media.as_bytes());
    mac.update(parent.as_bytes());
    let secret = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    format!("{PREFIX}{media}.{parent}.{secret}")
}

fn binding(token: &str) -> Result<Option<(Uuid, Uuid)>, AuthenticationError> {
    let Some(rest) = token.strip_prefix(PREFIX) else {
        return Ok(None);
    };
    let mut fields = rest.split('.');
    let invalid = || AuthenticationError::InvalidCredentials;
    let media = fields
        .next()
        .and_then(|v| Uuid::parse_str(v).ok())
        .ok_or_else(invalid)?;
    let parent = fields
        .next()
        .and_then(|v| Uuid::parse_str(v).ok())
        .ok_or_else(invalid)?;
    let secret = fields.next().ok_or_else(invalid)?;
    if secret.len() != 43
        || !secret
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        || fields.next().is_some()
    {
        return Err(invalid());
    }
    Ok(Some((media, parent)))
}

impl AuthenticationService {
    /// Recheck the login under the same account lock as global sign-out.
    /// A legacy URL ticket has no parent binding once issued, so a request
    /// authorized before a security change must not mint one afterwards.
    #[cfg(feature = "database")]
    pub async fn issue_playback_ticket(
        &self,
        user_id: Uuid,
        parent_id: Uuid,
        lifetime: Duration,
    ) -> Result<SessionToken, AuthenticationError> {
        let (service, transaction) =
            self.begin_user_transaction(user_id).await?;
        let parent = service
            .session_store
            .find_by_id(parent_id)
            .await?
            .ok_or(AuthenticationError::SessionExpired)?;
        if parent.user_id != user_id
            || parent.revoked
            || parent.expires_at <= Utc::now()
            || (parent.scope != SessionScope::Full
                && !parent.is_pin_authenticated())
        {
            return Err(AuthenticationError::SessionExpired);
        }
        let ticket = service
            .issue_playback_session(user_id, parent.device_session_id, lifetime)
            .await?;
        super::transaction::commit(transaction).await?;
        Ok(ticket)
    }

    /// Media authority with a five-minute sliding window. Each renewal goes
    /// through the ticket endpoint, so it requires the currently authorized
    /// login (`login_token` must be the token of `parent_id`) and a fresh
    /// content-access check there. While the grant is live the same value is
    /// returned with a later expiry; otherwise a new grant is issued.
    pub async fn issue_playback_credential(
        &self,
        user_id: Uuid,
        parent_id: Uuid,
        login_token: &str,
        media_id: Uuid,
    ) -> Result<PlaybackCredential, AuthenticationError> {
        // Looking the parent up by the presented token proves that the
        // derivation key is the parent's own login token.
        let parent = self
            .session_store
            .find_by_hash(&self.crypto.hash_token(login_token))
            .await?
            .ok_or(AuthenticationError::SessionExpired)?
            .record;
        let now = Utc::now();
        if parent.id != parent_id
            || parent.revoked
            || parent.expires_at <= now
            || parent.user_id != user_id
            || (parent.scope != SessionScope::Full
                && !parent.is_pin_authenticated())
        {
            return Err(AuthenticationError::InvalidCredentials);
        }
        let expires_at = (now + grant_window()).min(parent.expires_at);
        if let Some(grant) = self
            .session_store
            .find_live_playback_grant(user_id, parent_id, media_id)
            .await?
        {
            let value = grant_value(login_token, grant, media_id, parent_id);
            // Matches only the same live, unrevoked row with this exact
            // credential hash; a grant that lapsed in between is not revived.
            if let Some(expires_at) = self
                .session_store
                .extend_playback_grant(
                    grant,
                    &self.crypto.hash_token(&value),
                    expires_at,
                )
                .await?
            {
                return Ok(PlaybackCredential { value, expires_at });
            }
        }
        let grant = Uuid::new_v4();
        let value = grant_value(login_token, grant, media_id, parent_id);
        self.session_store
            .insert_playback_grant(PlaybackGrantRecord {
                id: grant,
                user_id,
                device_session_id: parent.device_session_id,
                parent_session_id: parent_id,
                media_id,
                token_hash: &self.crypto.hash_token(&value),
                created_at: now,
                expires_at,
            })
            .await?;
        Ok(PlaybackCredential { value, expires_at })
    }

    pub(super) async fn validate_playback_binding(
        &self,
        token: &str,
        record: &AuthSessionRecord,
    ) -> Result<Option<Uuid>, AuthenticationError> {
        let Some((media, parent_id)) = binding(token)? else {
            return Ok(None);
        };
        let parent = self
            .session_store
            .find_by_id(parent_id)
            .await?
            .ok_or(AuthenticationError::SessionExpired)?;
        // Rotation fails closed too: the native owner must obtain a fresh ticket
        // using the new login and replace the asset, preserving observed position.
        if record.scope != SessionScope::Playback
            || record.is_pin_authenticated()
            || parent.revoked
            || parent.expires_at <= Utc::now()
            || parent.user_id != record.user_id
            || parent.device_session_id != record.device_session_id
            || (parent.scope != SessionScope::Full
                && !parent.is_pin_authenticated())
        {
            return Err(AuthenticationError::SessionExpired);
        }
        Ok(Some(media))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grant_value_is_stable_per_grant_and_bound_to_every_input() {
        let (grant, media, parent) =
            (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let value = grant_value("login-a", grant, media, parent);
        assert_eq!(value, grant_value("login-a", grant, media, parent));
        assert_eq!(binding(&value).unwrap(), Some((media, parent)));
        for other in [
            grant_value("login-b", grant, media, parent),
            grant_value("login-a", Uuid::new_v4(), media, parent),
            grant_value("login-a", grant, Uuid::new_v4(), parent),
            grant_value("login-a", grant, media, Uuid::new_v4()),
        ] {
            assert_ne!(other, value);
            assert!(binding(&other).unwrap().is_some());
        }
    }
}
