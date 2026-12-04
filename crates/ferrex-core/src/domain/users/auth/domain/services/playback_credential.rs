//! The complete credential, including its binding, is hashed in auth_sessions.
//! Editing a media or parent ID therefore invalidates the secret. No new token
//! database or signing key is needed, and ordinary revocation remains authoritative.
use super::*;

const PREFIX: &str = "fp1.";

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
    /// Five-minute, non-refreshable media authority. Renewal requires a currently
    /// authorized login and a fresh content-access check at the ticket endpoint.
    pub async fn issue_playback_credential(
        &self,
        user_id: Uuid,
        parent_id: Uuid,
        media_id: Uuid,
    ) -> Result<PlaybackCredential, AuthenticationError> {
        let parent = self
            .session_store
            .find_by_id(parent_id)
            .await?
            .ok_or(AuthenticationError::SessionExpired)?;
        if parent.revoked
            || parent.expires_at <= Utc::now()
            || parent.user_id != user_id
            || (parent.scope != SessionScope::Full
                && !parent.is_pin_authenticated())
        {
            return Err(AuthenticationError::InvalidCredentials);
        }
        let secret =
            SessionToken::generate(Duration::minutes(5)).map_err(|_| {
                AuthenticationError::DatabaseError(anyhow::anyhow!(
                    "credential generation failed"
                ))
            })?;
        let value =
            format!("{PREFIX}{media_id}.{parent_id}.{}", secret.as_str());
        let expires_at = secret.expires_at().min(parent.expires_at);
        self.session_store
            .insert_session(
                user_id,
                parent.device_session_id,
                SessionScope::Playback,
                &self.crypto.hash_token(&value),
                secret.created_at(),
                expires_at,
            )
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
