//! Authorized hydration shared by navigation and feature consumers.
use ferrex_client_core::{
    ResponseError,
    feature::{FeatureGrant, FeatureRequest, FeatureRequestError},
    references::{
        ContentId, ContentKind, ContentResolution, ContentRoute,
        ReferenceRequest,
    },
};
use std::sync::Arc;

#[uniffi::remote(Enum)]
pub enum ContentKind {
    Movie,
    Series,
    Season,
    Episode,
}

#[uniffi::remote(Record)]
pub struct ContentId {
    pub kind: ContentKind,
    pub media_id: String,
}

#[uniffi::remote(Record)]
pub struct ContentRoute {
    pub item: ContentId,
    pub library_id: String,
    pub series_id: Option<String>,
    pub season_id: Option<String>,
}

#[uniffi::remote(Record)]
pub struct ContentResolution {
    pub item: ContentId,
    pub route: Option<ContentRoute>,
}

/// A bounded reference request tied to its verified authority.
#[derive(Debug, uniffi::Object)]
pub struct ReferenceRequestHandle(ReferenceRequest);

#[uniffi::export]
impl ReferenceRequestHandle {
    #[uniffi::constructor]
    pub fn new(
        grant: FeatureGrant,
        request_id: String,
        items: Vec<ContentId>,
    ) -> Result<Arc<Self>, FeatureRequestError> {
        Ok(Arc::new(Self(ReferenceRequest::new(
            grant,
            &request_id,
            &items,
        )?)))
    }

    pub fn request(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.request()
    }

    pub fn decode(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Vec<ContentResolution>, ResponseError> {
        self.0.decode(status, retry_after.as_deref(), &body)
    }
}
