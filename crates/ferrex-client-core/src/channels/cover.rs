//! Editable channel artwork is separate from both the programme definition
//! and the active run. Only an explicit save carries a command and revision.
use super::{
    ChannelClient, Error, FeatureGrant, FeatureMethod, FeatureRequest, Refusal,
    id, response,
};
use crate::home::{HomeChannelArtwork, channel_art};
use ferrex_api_types::api::{
    routes::v1,
    types::{artwork::*, native_capabilities::NativeCapabilities},
};
use uuid::Uuid;

/// A crop in ten-thousandths of the original source image.
pub use ferrex_api_types::api::types::artwork::ArtworkCrop as ChannelCrop;
const MAX_BYTES: usize = 64 * 1024;

/// Server support attached to the directory's exact login.
#[derive(Clone, Debug)]
pub struct ChannelCovers(FeatureGrant);

/// A projection retained by the editor. The unedited slots and their crops
/// are copied from the response when one of the images is replaced.
#[derive(Clone, Debug)]
pub struct ChannelCover {
    grant: FeatureGrant,
    channel: Uuid,
    base: ArtworkPresentation,
}

/// Destination in the channel's artwork, independent of the source category.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelCoverSlot {
    /// Vertical library tile.
    Poster,
    /// Wide shelf and guide image.
    Backdrop,
    /// Smaller programme tile.
    Thumbnail,
}

/// Source selected in a single-slot edit. A missing choice restores automatic artwork.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelCoverPick {
    /// A catalog image or the existing attachment on this channel.
    Image {
        /// Authorized source.
        iid: String,
        /// Bounded portion to show.
        crop: ChannelCrop,
    },
    /// A staged photo, attached only by the final command.
    Photo {
        /// One-time staging operation.
        upload: String,
        /// Bounded portion to show.
        crop: ChannelCrop,
    },
}

impl ChannelClient {
    /// Optional service. An old server can still serve the whole guide.
    pub fn cover_capabilities(&self) -> FeatureRequest {
        FeatureRequest::new(
            FeatureMethod::Get,
            v1::native::CAPABILITIES,
            MAX_BYTES,
        )
    }

    /// Ignore unrelated capabilities. Never assume the size category of
    /// a catalog image from its target slot.
    pub fn covers(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Option<ChannelCovers>, Refusal> {
        let mut data =
            response::decode_json(status, retry_after, body, MAX_BYTES)?
                .ok_or(Refusal::Malformed)?;
        if let Some(map) = data.as_object_mut() {
            map.retain(|key, _| {
                matches!(
                    key.as_str(),
                    "schema_version" | "server_id" | "artwork"
                )
            });
        }
        let caps: NativeCapabilities =
            serde_json::from_value(data).map_err(|_| Refusal::Malformed)?;
        if caps.server_id.to_string() != self.grant.server_id {
            return Err(Refusal::Malformed);
        }
        Ok((caps.schema_version == 1
            && caps.artwork.is_some_and(|art| {
                art.version == ARTWORK_VERSION
                    && art.source_metadata_version
                        == Some(ARTWORK_SOURCE_METADATA_VERSION)
            }))
        .then(|| ChannelCovers(self.grant.clone())))
    }
}

fn path(channel: Uuid) -> String {
    format!("/api/v1/artwork/channel/{channel}")
}
fn stage(upload: &str) -> Result<String, Error> {
    Ok(format!("/api/v1/artwork/uploads/{}", id(upload)?))
}

impl ChannelCovers {
    /// Fetch just one visible channel.
    pub fn read(&self, channel: &str) -> Result<FeatureRequest, Error> {
        Ok(FeatureRequest::new(
            FeatureMethod::Get,
            path(id(channel)?),
            MAX_BYTES,
        ))
    }

    /// Check the projection before using its crop or opening the editor.
    pub fn decode(
        &self,
        channel: &str,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<ChannelCover, Refusal> {
        let base: ArtworkPresentation =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        for variant in [&base.poster, &base.backdrop, &base.thumbnail]
            .into_iter()
            .flatten()
        {
            if variant.iid.is_nil() || !variant.crop.is_valid() {
                return Err(Refusal::Malformed);
            }
        }
        Ok(ChannelCover {
            grant: self.0.clone(),
            channel: id(channel).map_err(|_| Refusal::Malformed)?,
            base,
        })
    }
}

fn preserve(slot: Option<&ArtworkVariant>) -> Option<ArtworkOverride> {
    slot.filter(|image| image.origin != ArtworkOrigin::Automatic)
        .map(|image| ArtworkOverride {
            source: ArtworkSelection::Existing { iid: image.iid },
            crop: image.crop,
        })
}

impl ChannelCover {
    fn variant(&self, slot: ChannelCoverSlot) -> Option<&ArtworkVariant> {
        match slot {
            ChannelCoverSlot::Poster => self.base.poster.as_ref(),
            ChannelCoverSlot::Backdrop => self.base.backdrop.as_ref(),
            ChannelCoverSlot::Thumbnail => self.base.thumbnail.as_ref(),
        }
    }

    /// The display source for a slot, including automatic images.
    pub fn image(&self, slot: ChannelCoverSlot) -> Option<HomeChannelArtwork> {
        self.variant(slot).and_then(channel_art)
    }

    /// Whether resetting this slot to automatic is meaningful.
    pub fn customized(&self, slot: ChannelCoverSlot) -> bool {
        preserve(self.variant(slot)).is_some()
    }

    fn current(&self, grant: &FeatureGrant) -> Result<(), Error> {
        if grant != &self.grant {
            Err(Error::Stale)
        } else {
            Ok(())
        }
    }

    /// The host supplies the bounded binary image body directly, outside
    /// the JSON bridge. No upload occurs when a user simply opens the editor.
    pub fn upload(
        &self,
        grant: &FeatureGrant,
        upload: &str,
        length: u64,
    ) -> Result<FeatureRequest, Error> {
        self.current(grant)?;
        if length == 0 || length > ARTWORK_MAX_UPLOAD_BYTES as u64 {
            return Err(Error::Invalid);
        }
        Ok(FeatureRequest::new(
            FeatureMethod::Post,
            stage(upload)?,
            MAX_BYTES,
        ))
    }

    /// Verify that the fully staged photo is the operation we started.
    pub fn check_upload(
        &self,
        upload: &str,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<String, Refusal> {
        let photo: ArtworkUpload =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        if photo.upload_id.is_nil()
            || photo.upload_id.to_string() != upload
            || photo.iid.is_nil()
            || photo.width == 0
            || photo.height == 0
        {
            return Err(Refusal::Malformed);
        }
        Ok(photo.iid.to_string())
    }

    /// Discard a stage when a save failed. Already attached images are protected by the server.
    pub fn discard(
        &self,
        grant: &FeatureGrant,
        upload: &str,
    ) -> Result<FeatureRequest, Error> {
        self.current(grant)?;
        Ok(FeatureRequest::new(
            FeatureMethod::Delete,
            stage(upload)?,
            MAX_BYTES,
        ))
    }

    /// Replace just one choice. Other automatic images must remain automatic.
    pub fn save(
        &self,
        grant: &FeatureGrant,
        operation: &str,
        slot: ChannelCoverSlot,
        choice: Option<ChannelCoverPick>,
    ) -> Result<FeatureRequest, Error> {
        self.current(grant)?;
        let mut request = UpdateArtworkRequest {
            command_id: id(operation)?,
            expected_revision: self.base.revision,
            poster: preserve(self.base.poster.as_ref()),
            backdrop: preserve(self.base.backdrop.as_ref()),
            thumbnail: preserve(self.base.thumbnail.as_ref()),
        };
        let target = match slot {
            ChannelCoverSlot::Poster => &mut request.poster,
            ChannelCoverSlot::Backdrop => &mut request.backdrop,
            ChannelCoverSlot::Thumbnail => &mut request.thumbnail,
        };
        *target = match choice {
            Some(ChannelCoverPick::Image { iid, crop }) if crop.is_valid() => {
                Some(ArtworkOverride {
                    source: ArtworkSelection::Existing { iid: id(&iid)? },
                    crop,
                })
            }
            Some(ChannelCoverPick::Photo { upload, crop })
                if crop.is_valid() =>
            {
                Some(ArtworkOverride {
                    source: ArtworkSelection::Upload {
                        upload_id: id(&upload)?,
                    },
                    crop,
                })
            }
            Some(_) => return Err(Error::Invalid),
            None => None,
        };
        FeatureRequest::new(FeatureMethod::Put, path(self.channel), MAX_BYTES)
            .with_body(&request)
    }

    /// The server returns the channel's current projection. A subsequent
    /// edit by another client calls for reloading, never a write retry.
    pub fn saved(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Self, Refusal> {
        let new = ChannelCovers(self.grant.clone()).decode(
            &self.channel.to_string(),
            status,
            retry_after,
            body,
        )?;
        if self.base.revision.checked_add(1) != Some(new.base.revision) {
            return Err(Refusal::Malformed);
        }
        Ok(new)
    }
}
