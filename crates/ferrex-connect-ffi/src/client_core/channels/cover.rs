//! One editable projection per channel. No host path or JSON construction.
use super::ChannelClientHandle;
use ferrex_client_core::{
    ResponseError,
    channels::{
        ChannelCover, ChannelCoverPick, ChannelCoverSlot, ChannelCovers,
        ChannelCrop,
    },
    feature::{FeatureGrant, FeatureRequest, FeatureRequestError},
    home::HomeChannelArtwork,
};
use std::sync::Arc;

#[uniffi::remote(Record)]
pub struct ChannelCrop {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

#[uniffi::remote(Enum)]
pub enum ChannelCoverSlot {
    Poster,
    Backdrop,
    Thumbnail,
}

#[uniffi::remote(Enum)]
pub enum ChannelCoverPick {
    Image { iid: String, crop: ChannelCrop },
    Photo { upload: String, crop: ChannelCrop },
}

#[derive(Debug, uniffi::Object)]
pub struct ChannelCoversHandle(ChannelCovers);

#[derive(Debug, uniffi::Object)]
pub struct ChannelCoverHandle(ChannelCover);

#[uniffi::export]
impl ChannelClientHandle {
    pub fn cover_capabilities(&self) -> FeatureRequest {
        self.0.cover_capabilities()
    }
    pub fn covers(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Option<Arc<ChannelCoversHandle>>, ResponseError> {
        Ok(self
            .0
            .covers(status, retry_after.as_deref(), &body)?
            .map(|service| Arc::new(ChannelCoversHandle(service))))
    }
}

#[uniffi::export]
impl ChannelCoversHandle {
    pub fn read(
        &self,
        channel: String,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.read(&channel)
    }
    pub fn decode(
        &self,
        channel: String,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Arc<ChannelCoverHandle>, ResponseError> {
        Ok(Arc::new(ChannelCoverHandle(self.0.decode(
            &channel,
            status,
            retry_after.as_deref(),
            &body,
        )?)))
    }
}

#[uniffi::export]
impl ChannelCoverHandle {
    pub fn image(&self, slot: ChannelCoverSlot) -> Option<HomeChannelArtwork> {
        self.0.image(slot)
    }
    pub fn customized(&self, slot: ChannelCoverSlot) -> bool {
        self.0.customized(slot)
    }
    pub fn upload(
        &self,
        grant: FeatureGrant,
        upload: String,
        length: u64,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.upload(&grant, &upload, length)
    }
    pub fn check_upload(
        &self,
        upload: String,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<String, ResponseError> {
        self.0
            .check_upload(&upload, status, retry_after.as_deref(), &body)
    }
    pub fn discard(
        &self,
        grant: FeatureGrant,
        upload: String,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.discard(&grant, &upload)
    }
    pub fn save(
        &self,
        grant: FeatureGrant,
        operation: String,
        slot: ChannelCoverSlot,
        choice: Option<ChannelCoverPick>,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.save(&grant, &operation, slot, choice)
    }
    pub fn saved(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Arc<Self>, ResponseError> {
        Ok(Arc::new(Self(self.0.saved(
            status,
            retry_after.as_deref(),
            &body,
        )?)))
    }
}
