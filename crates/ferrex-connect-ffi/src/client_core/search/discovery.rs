//! Collection builder. A run handle can only be made from a start answer.
use ferrex_client_core::{
    ResponseError,
    collections::progress::BuilderProgress,
    collections::{builder::BuilderPick, write::CollectionWrite},
    feature::{FeatureGrant, FeatureRequest, FeatureRequestError},
    references::ContentId,
    search::{
        SearchCard,
        discovery::{
            self, Discover, DiscoverChoice, DiscoverPage, DiscoverPoll,
            DiscoverTicket, DiscoverUpdate,
        },
    },
};
use std::sync::Arc;

#[uniffi::remote(Record)]
pub struct BuilderPick {
    pub item: ContentId,
    pub included: bool,
}

#[uniffi::remote(Record)]
pub struct DiscoverChoice {
    pub card: SearchCard,
    pub facts: Vec<String>,
    pub interpretation: Option<String>,
}

#[uniffi::remote(Record)]
pub struct DiscoverPage {
    pub query: String,
    pub interpretation: Option<String>,
    pub can_refine: bool,
    pub choices: Vec<DiscoverChoice>,
    pub coverage: String,
    pub requirements: Option<String>,
    pub notices: Vec<String>,
}

#[uniffi::remote(Enum)]
pub enum DiscoverPoll {
    Pending,
    Failed,
    Cancelled,
    Ready { page: DiscoverPage },
}

#[uniffi::remote(Record)]
pub struct DiscoverUpdate {
    pub result: DiscoverPoll,
    pub progress: Option<BuilderProgress>,
}

#[uniffi::export]
pub fn discovery_capabilities() -> FeatureRequest {
    discovery::discovery_capabilities()
}

#[uniffi::export]
pub fn decode_discovery_support(
    status: u16,
    retry_after: Option<String>,
    body: Vec<u8>,
) -> Result<bool, ResponseError> {
    discovery::decode_discovery_support(status, retry_after.as_deref(), &body)
}

/// A user-approved request.
#[derive(Debug, uniffi::Object)]
pub struct DiscoverRequestHandle(Arc<Discover>);

#[uniffi::export]
impl DiscoverRequestHandle {
    #[uniffi::constructor]
    pub fn new(
        grant: FeatureGrant,
        request_id: String,
        text: String,
    ) -> Result<Arc<Self>, FeatureRequestError> {
        Ok(Arc::new(Self(Arc::new(Discover::new(
            grant,
            &request_id,
            &text,
        )?))))
    }

    pub fn start(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.start()
    }

    pub fn started(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Arc<DiscoverRunHandle>, ResponseError> {
        let ticket = self.0.started(status, retry_after.as_deref(), &body)?;
        Ok(Arc::new(DiscoverRunHandle(Arc::clone(&self.0), ticket)))
    }
}

/// One acknowledged start. The ids cannot be substituted by the host.
#[derive(Debug, uniffi::Object)]
pub struct DiscoverRunHandle(Arc<Discover>, DiscoverTicket);

#[uniffi::export]
impl DiscoverRunHandle {
    pub fn prepare_collection(
        &self,
        operation_id: String,
        title: String,
        picks: Vec<BuilderPick>,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<CollectionWrite, ResponseError> {
        self.0.prepare_collection(
            &self.1,
            &operation_id,
            &title,
            &picks,
            status,
            retry_after.as_deref(),
            &body,
        )
    }

    pub fn review(&self) -> FeatureRequest {
        self.0.review()
    }
    pub fn follow_up(
        &self,
        request_id: String,
        instruction: String,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Arc<DiscoverRequestHandle>, ResponseError> {
        let request = self.0.follow_up(
            &self.1,
            &request_id,
            &instruction,
            status,
            retry_after.as_deref(),
            &body,
        )?;
        Ok(Arc::new(DiscoverRequestHandle(Arc::new(request))))
    }
    pub fn update(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<DiscoverUpdate, ResponseError> {
        self.0
            .update(&self.1, status, retry_after.as_deref(), &body)
    }
    pub fn read(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.1.read()
    }
    pub fn decode(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<DiscoverPoll, ResponseError> {
        self.0.poll(&self.1, status, retry_after.as_deref(), &body)
    }
    pub fn cancel(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.1.cancel()
    }
    pub fn cancelled(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<bool, ResponseError> {
        self.1.cancelled(status, retry_after.as_deref(), &body)
    }
}
