//! Opaque observed edit bases. The only mutation output is a journal command.
use ferrex_client_core::{
    ResponseError,
    collections::{
        authoring::{
            self, CollectionActions, CollectionAddition, CollectionAuthoring,
            CollectionChanges, CollectionEditBase, CollectionEditKind,
            CollectionEditRow, CollectionMove,
        },
        read::CollectionHeader,
        write::CollectionWrite,
    },
    feature::{FeatureGrant, FeatureRequest, FeatureRequestError},
    references::{ContentId, ContentRoute},
};
use std::sync::Arc;

#[uniffi::remote(Record)]
pub struct CollectionActions {
    pub browse: bool,
    pub manual: bool,
    pub live: bool,
    pub terminal_resolution: bool,
}

#[uniffi::remote(Enum)]
pub enum CollectionEditKind {
    Manual,
    Live,
    Browse,
    ReadOnly,
}

#[uniffi::remote(Record)]
pub struct CollectionEditRow {
    pub key: String,
    pub position: u32,
    pub item: Option<ContentId>,
    pub title: Option<String>,
    pub restricted: bool,
}

#[uniffi::remote(Record)]
pub struct CollectionAddition {
    pub key: String,
    pub route: ContentRoute,
}

#[uniffi::remote(Record)]
pub struct CollectionMove {
    pub key: String,
    pub before: Option<String>,
}

#[uniffi::remote(Record)]
pub struct CollectionChanges {
    pub title: Option<String>,
    pub removed: Vec<String>,
    pub added: Vec<CollectionAddition>,
    pub moves: Vec<CollectionMove>,
}

#[uniffi::export]
pub fn collection_authoring_capabilities() -> FeatureRequest {
    authoring::collection_authoring_capabilities()
}

/// Negotiated server support and the grant the answer was fetched under.
#[derive(Debug, uniffi::Object)]
pub struct CollectionAuthoringHandle(pub(super) CollectionAuthoring);

#[uniffi::export]
impl CollectionAuthoringHandle {
    #[uniffi::constructor]
    pub fn decode(
        grant: FeatureGrant,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Arc<Self>, ResponseError> {
        Ok(Arc::new(Self(CollectionAuthoring::decode(
            grant,
            status,
            retry_after.as_deref(),
            &body,
        )?)))
    }

    pub fn actions(&self) -> CollectionActions {
        self.0.actions()
    }
    pub fn members(
        &self,
        header: CollectionHeader,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.members(&header)
    }
    pub fn snapshot(
        &self,
        header: CollectionHeader,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Arc<CollectionEditBaseHandle>, ResponseError> {
        Ok(Arc::new(CollectionEditBaseHandle(self.0.snapshot(
            &header,
            status,
            retry_after.as_deref(),
            &body,
        )?)))
    }
}

/// A complete snapshot preserved through title, membership and order edits.
#[derive(Debug, uniffi::Object)]
pub struct CollectionEditBaseHandle(pub(super) CollectionEditBase);

#[uniffi::export]
impl CollectionEditBaseHandle {
    pub fn title(&self) -> String {
        self.0.title()
    }
    pub fn kind(&self) -> CollectionEditKind {
        self.0.kind()
    }
    pub fn count(&self) -> u32 {
        self.0.count()
    }
    pub fn window(&self, offset: u32, limit: u32) -> Vec<CollectionEditRow> {
        self.0.window(offset, limit)
    }
    pub fn prepare(
        &self,
        grant: FeatureGrant,
        operation: String,
        changes: CollectionChanges,
    ) -> Result<CollectionWrite, FeatureRequestError> {
        self.0.prepare(&grant, &operation, changes)
    }
}
