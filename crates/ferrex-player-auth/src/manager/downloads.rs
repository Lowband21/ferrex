//! One encrypted library per remembered sign-in. The wrapping key is part
//! of the atomic credential write and never crosses the service boundary.
use super::*;
use crate::storage::DownloadKey;
use ferrex_player_api::catalog::offline::{self, Shelf};
use std::sync::{Mutex as FileLock, atomic::AtomicBool};

/// Revocable, login-bound access to local copies.
pub struct SavedLibrary {
    /// Account that explicitly downloaded the media.
    pub account: Uuid,
    /// Verified server identity, independent of the network address.
    pub server: Uuid,
    expiry: Option<DateTime<Utc>>,
    epoch: u64,
    generation: Arc<AtomicU64>,
    open: AtomicBool,
    shelf: FileLock<Option<Shelf>>,
}

impl std::fmt::Debug for SavedLibrary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SavedLibrary").finish_non_exhaustive()
    }
}

impl SavedLibrary {
    /// Synchronous fence, also checked while playing from the decoder buffer.
    pub fn current(&self) -> bool {
        self.open.load(Ordering::SeqCst)
            && self.generation.load(Ordering::SeqCst) == self.epoch
            && self.expiry.is_none_or(|t| t > Utc::now())
    }

    /// Execute a bounded read or write on a blocking worker.
    pub fn access<T>(
        &self,
        f: impl FnOnce(&mut Shelf) -> Result<T, offline::Error>,
    ) -> Result<T, offline::Error> {
        let mut guard =
            self.shelf.lock().map_err(|_| offline::Error::Storage)?;
        if !self.current() {
            return Err(offline::Error::Denied);
        }
        let value = f(guard.as_mut().ok_or(offline::Error::Denied)?)?;
        if !self.current() {
            return Err(offline::Error::Denied);
        }
        Ok(value)
    }

    async fn close(self: Arc<Self>, erase: bool) {
        self.open.store(false, Ordering::SeqCst);
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(mut locked) = self.shelf.lock()
                && let Some(mut store) = locked.take()
                && erase
            {
                let _ = store.erase();
            }
        })
        .await;
    }
}

impl AuthManager {
    pub(super) async fn release_downloads(&self) {
        let old = self.downloads.lock().await.take();
        if let Some(old) = old {
            old.close(false).await;
        }
    }

    pub(super) async fn close_downloads(&self) {
        let old = self.downloads.lock().await.take();
        if let Some(old) = old {
            old.close(true).await;
        }
    }

    pub(crate) async fn saved_library(
        &self,
        account: Uuid,
        create_for: Option<Uuid>,
    ) -> AuthResult<Option<Arc<SavedLibrary>>> {
        let _commit = self.session_commit.lock().await;
        let epoch = self.session_epoch.load(Ordering::SeqCst);
        self.check_epoch(epoch)?;
        let mut current = self.downloads.lock().await;
        if let Some(active) = current.as_ref().filter(|v| v.current()) {
            return Ok((active.account == account
                && create_for.is_none_or(|s| active.server == s))
            .then(|| active.clone()));
        }
        if let Some(old) = current.take() {
            old.close(false).await;
        }
        if create_for.is_none() && !self.auth_storage.has_downloads().await {
            return Ok(None);
        }
        if !self
            .auth_storage
            .is_auto_login_enabled(&account)
            .await
            .unwrap_or(false)
        {
            return Ok(None);
        }
        let fingerprint = self.device_auth_cache_fingerprint().await?;
        let Some(old) = self
            .auth_storage
            .load_envelope(&fingerprint)
            .await
            .map_err(|e| AuthError::Internal(e.to_string()))?
        else {
            return Ok(None);
        };
        if old.auth.user.id != account
            || !old.auth.user.preferences.auto_login_enabled
            || old.auth.server_url != self.api_client.scope_key()
            || old
                .auth
                .device_trust_expires_at
                .is_some_and(|t| t <= Utc::now())
        {
            return Ok(None);
        }
        let key = match old.media {
            Some(existing)
                if create_for.is_none_or(|id| id == existing.server) =>
            {
                existing
            }
            None if create_for.is_some() => {
                if !self
                    .get_current_user()
                    .await
                    .is_some_and(|u| u.id == account)
                {
                    return Ok(None);
                }
                let server = create_for.ok_or(AuthError::NotAuthenticated)?;
                let device = Uuid::new_v4();
                let secret = offline::random_key();
                self.check_epoch(epoch)?;
                self.auth_storage
                    .save_envelope(
                        &old.auth,
                        &fingerprint,
                        Some(DownloadKey {
                            server,
                            device,
                            secret: secret.clone(),
                        }),
                    )
                    .await
                    .map_err(|e| AuthError::Internal(e.to_string()))?;
                DownloadKey {
                    server,
                    device,
                    secret,
                }
            }
            _ => return Ok(None),
        };
        let root = self.auth_storage.cache_path().with_file_name("downloads");
        let server = key.server;
        let shelf = tokio::task::spawn_blocking(move || {
            Shelf::open(
                &root,
                key.secret,
                key.device.to_string(),
                server.to_string(),
                account.to_string(),
                256 * 1024 * 1024 * 1024,
            )
        })
        .await
        .map_err(|e| AuthError::Internal(e.to_string()))?
        .map_err(|e| AuthError::Internal(e.to_string()))?;
        self.check_epoch(epoch)?;
        let saved = Arc::new(SavedLibrary {
            account,
            server,
            expiry: old.auth.device_trust_expires_at,
            epoch,
            generation: self.session_epoch.clone(),
            open: AtomicBool::new(true),
            shelf: FileLock::new(Some(shelf)),
        });
        *current = Some(saved.clone());
        Ok(Some(saved))
    }
}
