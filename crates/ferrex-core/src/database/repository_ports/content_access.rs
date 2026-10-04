use crate::{
    api::types::content_access::UpdateContentAccessRequest,
    domain::content_access::{AccountContentPolicy, AuthorizedCorpus},
    error::Result,
};
use async_trait::async_trait;
use ferrex_model::MediaID;
use uuid::Uuid;

#[async_trait]
pub trait ContentAccessRepository: Send + Sync {
    async fn resolve_corpus(
        &self,
        account_id: Uuid,
    ) -> Result<AuthorizedCorpus>;
    async fn get_policy(
        &self,
        account_id: Uuid,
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
    async fn ensure_blob_access(
        &self,
        corpus: &AuthorizedCorpus,
        token: &str,
    ) -> Result<bool>;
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
    async fn get_policy(&self, _: Uuid) -> Result<AccountContentPolicy> {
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
}
