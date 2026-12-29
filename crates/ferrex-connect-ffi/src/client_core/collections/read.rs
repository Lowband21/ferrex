//! Paged, revision-consistent directory and normal membership.
use ferrex_client_core::{
    ResponseError,
    collections::read::{
        self, CollectionDirectory, CollectionDirectoryPage, CollectionHeader,
        CollectionItem, CollectionItems, CollectionItemsPage,
    },
    feature::{FeatureGrant, FeatureRequest, FeatureRequestError},
    references::{ContentId, ContentKind},
};
use std::sync::{Arc, Mutex};
#[uniffi::remote(Record)]
pub struct CollectionHeader {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub revision: u64,
    pub owned: bool,
    pub manual: bool,
    pub personal: bool,
    pub visibility: Option<String>,
    pub library_id: Option<String>,
    pub add_kinds: Vec<ContentKind>,
    pub poster_id: Option<String>,
}

#[uniffi::remote(Record)]
pub struct CollectionItem {
    pub catalog: Option<ferrex_client_core::catalog::CatalogTarget>,
    pub key: String,
    pub item: ContentId,
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub position: u32,
}

#[uniffi::remote(Record)]
pub struct CollectionDirectoryPage {
    pub collections: Vec<CollectionHeader>,
    pub more: bool,
}

#[uniffi::remote(Record)]
pub struct CollectionItemsPage {
    pub items: Vec<CollectionItem>,
    pub more: bool,
}

#[uniffi::export]
pub fn collection_detail(
    collection: String,
) -> Result<FeatureRequest, FeatureRequestError> {
    read::collection_detail(&collection)
}

#[uniffi::export]
pub fn decode_collection_detail(
    grant: FeatureGrant,
    collection: String,
    status: u16,
    retry_after: Option<String>,
    body: Vec<u8>,
) -> Result<Option<CollectionHeader>, ResponseError> {
    read::decode_collection_detail(
        &grant,
        &collection,
        status,
        retry_after.as_deref(),
        &body,
    )
}

/// One serial read. Only a checked answer can advance its cursor.
#[derive(Debug, uniffi::Object)]
pub struct CollectionDirectoryHandle(Mutex<CollectionDirectory>);

#[uniffi::export]
impl CollectionDirectoryHandle {
    #[uniffi::constructor]
    pub fn new(grant: FeatureGrant) -> Result<Arc<Self>, FeatureRequestError> {
        Ok(Arc::new(Self(Mutex::new(CollectionDirectory::new(grant)?))))
    }

    pub fn request(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.0
            .lock()
            .map_err(|_| FeatureRequestError::Stale)?
            .request()
    }

    pub fn decode(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<CollectionDirectoryPage, ResponseError> {
        self.0.lock().map_err(|_| ResponseError::Malformed)?.decode(
            status,
            retry_after.as_deref(),
            &body,
        )
    }
}

/// One serial read. Only a checked answer can advance its cursor.
#[derive(Debug, uniffi::Object)]
pub struct CollectionItemsHandle(Mutex<CollectionItems>);

#[uniffi::export]
impl CollectionItemsHandle {
    #[uniffi::constructor]
    pub fn new(
        collection: String,
        revision: u64,
    ) -> Result<Arc<Self>, FeatureRequestError> {
        Ok(Arc::new(Self(Mutex::new(CollectionItems::new(
            &collection,
            revision,
        )?))))
    }

    pub fn request(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.0
            .lock()
            .map_err(|_| FeatureRequestError::Stale)?
            .request()
    }

    pub fn decode(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<CollectionItemsPage, ResponseError> {
        self.0.lock().map_err(|_| ResponseError::Malformed)?.decode(
            status,
            retry_after.as_deref(),
            &body,
        )
    }
}
