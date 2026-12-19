use crate::{
    api::types::content_access::UpdateContentAccessRequest,
    domain::content_access::{AccountContentPolicy, AuthorizedCorpus},
    error::Result,
};
use async_trait::async_trait;
use ferrex_model::MediaID;
use std::collections::HashSet;
use uuid::Uuid;

/// How an image blob token may be delivered to one account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobAuthorization {
    /// Stale corpus, unknown token or no readable owner: indistinguishable.
    Denied,
    /// A readable catalog image; bytes are served from the blob file store.
    Catalog,
    /// A readable attached custom-artwork upload, served from these bytes.
    Artwork(Vec<u8>),
}

#[async_trait]
pub trait ContentAccessRepository: Send + Sync {
    async fn resolve_corpus(
        &self,
        account_id: Uuid,
    ) -> Result<AuthorizedCorpus>;
    /// Unfiltered operations need both broad policy and access to private roots.
    async fn can_read_all_libraries(&self, account_id: Uuid) -> Result<bool>;
    /// A complete policy visible to the authenticated administrator.
    async fn get_policy(
        &self,
        account_id: Uuid,
        reviewer: Uuid,
    ) -> Result<AccountContentPolicy>;
    async fn update_policy(
        &self,
        account_id: Uuid,
        updated_by: Uuid,
        request: UpdateContentAccessRequest,
    ) -> Result<AccountContentPolicy>;
    /// Ownership lookup runs before metadata hydration.
    async fn ensure_media_access(
        &self,
        corpus: &AuthorizedCorpus,
        media_id: MediaID,
    ) -> Result<bool>;
    /// The subset of `ids` that [`Self::ensure_media_access`] allows.
    async fn ensure_media_access_many(
        &self,
        corpus: &AuthorizedCorpus,
        ids: &[MediaID],
    ) -> Result<HashSet<MediaID>> {
        let mut seen = HashSet::with_capacity(ids.len());
        let mut allowed = HashSet::new();
        for &id in ids {
            if seen.insert(id) && self.ensure_media_access(corpus, id).await? {
                allowed.insert(id);
            }
        }
        Ok(allowed)
    }
    async fn ensure_file_access(
        &self,
        corpus: &AuthorizedCorpus,
        file_id: Uuid,
    ) -> Result<bool>;
    async fn ensure_image_access(
        &self,
        corpus: &AuthorizedCorpus,
        iid: Uuid,
    ) -> Result<bool>;
    /// The subset of `iids` that [`Self::ensure_image_access`] allows.
    async fn ensure_images_access(
        &self,
        corpus: &AuthorizedCorpus,
        iids: &[Uuid],
    ) -> Result<HashSet<Uuid>> {
        let mut seen = HashSet::with_capacity(iids.len());
        let mut allowed = HashSet::new();
        for &iid in iids {
            if seen.insert(iid) && self.ensure_image_access(corpus, iid).await?
            {
                allowed.insert(iid);
            }
        }
        Ok(allowed)
    }
    async fn ensure_blob_access(
        &self,
        corpus: &AuthorizedCorpus,
        token: &str,
    ) -> Result<bool>;
    /// Delivery decision for a blob token. Anything but `Denied` exactly when
    /// [`Self::ensure_blob_access`] allows the token; a readable custom
    /// artwork upload takes precedence over a catalog image.
    async fn authorize_blob(
        &self,
        corpus: &AuthorizedCorpus,
        token: &str,
    ) -> Result<BlobAuthorization>;
}

/// Builders used by partial application tests remain constructible but cannot
/// accidentally confer catalog authority without a configured policy repository.
#[derive(Debug)]
pub struct DenyContentAccessRepository;
#[async_trait]
impl ContentAccessRepository for DenyContentAccessRepository {
    async fn resolve_corpus(&self, _: Uuid) -> Result<AuthorizedCorpus> {
        Err(crate::error::MediaError::Internal(
            "Content access repository is not configured".into(),
        ))
    }
    async fn can_read_all_libraries(&self, _: Uuid) -> Result<bool> {
        Ok(false)
    }
    async fn get_policy(
        &self,
        _: Uuid,
        _: Uuid,
    ) -> Result<AccountContentPolicy> {
        Err(crate::error::MediaError::Internal(
            "Content access repository is not configured".into(),
        ))
    }
    async fn update_policy(
        &self,
        _: Uuid,
        _: Uuid,
        _: UpdateContentAccessRequest,
    ) -> Result<AccountContentPolicy> {
        Err(crate::error::MediaError::Internal(
            "Content access repository is not configured".into(),
        ))
    }
    async fn ensure_media_access(
        &self,
        _: &AuthorizedCorpus,
        _: MediaID,
    ) -> Result<bool> {
        Ok(false)
    }
    async fn ensure_file_access(
        &self,
        _: &AuthorizedCorpus,
        _: Uuid,
    ) -> Result<bool> {
        Ok(false)
    }
    async fn ensure_image_access(
        &self,
        _: &AuthorizedCorpus,
        _: Uuid,
    ) -> Result<bool> {
        Ok(false)
    }
    async fn ensure_blob_access(
        &self,
        _: &AuthorizedCorpus,
        _: &str,
    ) -> Result<bool> {
        Ok(false)
    }
    async fn authorize_blob(
        &self,
        _: &AuthorizedCorpus,
        _: &str,
    ) -> Result<BlobAuthorization> {
        Ok(BlobAuthorization::Denied)
    }
}
