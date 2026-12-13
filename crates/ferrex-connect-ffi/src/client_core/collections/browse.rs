//! Verified query preview and confirmation, with no write transport.
use super::super::CatalogIndexHandle;
use super::authoring::{CollectionAuthoringHandle, CollectionEditBaseHandle};
use ferrex_client_core::{
    ResponseError,
    collections::{
        browse::{CollectionBrowseBase, CollectionBrowseCapture},
        write::CollectionWrite,
    },
    feature::{FeatureGrant, FeatureRequest, FeatureRequestError},
};
use std::sync::Arc;

#[uniffi::export]
pub fn collection_capture(
    index: Arc<CatalogIndexHandle>,
) -> Option<Arc<CollectionBrowseCaptureHandle>> {
    index
        .0
        .collection_capture()
        .map(|capture| Arc::new(CollectionBrowseCaptureHandle(capture)))
}

#[derive(Debug, uniffi::Object)]
pub struct CollectionBrowseCaptureHandle(CollectionBrowseCapture);

#[uniffi::export]
impl CollectionBrowseCaptureHandle {
    pub fn preview(
        &self,
        authoring: Arc<CollectionAuthoringHandle>,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.preview(&authoring.0)
    }
    pub fn confirmed(
        &self,
        authoring: Arc<CollectionAuthoringHandle>,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Arc<CollectionBrowseBaseHandle>, ResponseError> {
        Ok(Arc::new(CollectionBrowseBaseHandle(self.0.confirmed(
            &authoring.0,
            status,
            retry_after.as_deref(),
            &body,
        )?)))
    }
}

#[derive(Debug, uniffi::Object)]
pub struct CollectionBrowseBaseHandle(CollectionBrowseBase);

#[uniffi::export]
impl CollectionBrowseBaseHandle {
    pub fn count(&self) -> u32 {
        self.0.count()
    }
    pub fn prepare(
        &self,
        grant: FeatureGrant,
        operation: String,
        title: String,
        previous: Option<Arc<CollectionEditBaseHandle>>,
    ) -> Result<CollectionWrite, FeatureRequestError> {
        self.0.prepare(
            &grant,
            &operation,
            &title,
            previous.as_ref().map(|h| &h.0),
        )
    }
}
