//! Stable entity identity artwork; deliberately independent of playback state.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const ARTWORK_VERSION: u32 = 1;
pub const ARTWORK_SOURCE_METADATA_VERSION: u32 = 1;
pub const ARTWORK_MAX_UPLOAD_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ArtworkEntity {
    Channel,
    Collection,
}

/// A normalized source-image rectangle, in units of 1/10000.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ArtworkCrop {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}
impl Default for ArtworkCrop {
    fn default() -> Self {
        Self {
            x: 0,
            y: 0,
            width: 10000,
            height: 10000,
        }
    }
}
impl ArtworkCrop {
    pub fn is_valid(self) -> bool {
        self.width > 0
            && self.height > 0
            && u32::from(self.x) + u32::from(self.width) <= 10000
            && u32::from(self.y) + u32::from(self.height) <= 10000
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ArtworkOrigin {
    Automatic,
    Selected,
    Uploaded,
}
/// Intrinsic catalog source, independent of the artwork display slot.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ArtworkImageCategory {
    Poster,
    Backdrop,
    Thumbnail,
    Profile,
}
impl ArtworkImageCategory {
    pub fn from_size(size: ferrex_model::ImageSize) -> Self {
        use ferrex_model::ImageSize;
        match size {
            ImageSize::Poster(_) => Self::Poster,
            ImageSize::Backdrop(_) => Self::Backdrop,
            ImageSize::Thumbnail(_) => Self::Thumbnail,
            ImageSize::Profile(_) => Self::Profile,
        }
    }
    pub fn image_size(self) -> ferrex_model::ImageSize {
        use ferrex_model::{ImageSize, image::BackdropSize};
        match self {
            Self::Poster => ImageSize::poster(),
            Self::Backdrop => ImageSize::Backdrop(BackdropSize::W780),
            Self::Thumbnail => ImageSize::thumbnail(),
            Self::Profile => ImageSize::profile(),
        }
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ArtworkImageSource {
    Catalog { category: ArtworkImageCategory },
    AttachedBlob,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArtworkVariant {
    pub iid: Uuid,
    pub origin: ArtworkOrigin,
    pub crop: ArtworkCrop,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_source: Option<ArtworkImageSource>,
}
impl ArtworkVariant {
    pub fn image_size(
        &self,
        target: ArtworkImageCategory,
        known: Option<(Uuid, ArtworkImageCategory)>,
        source_metadata: bool,
    ) -> Option<ferrex_model::ImageSize> {
        match self.image_source {
            Some(ArtworkImageSource::Catalog { category }) => {
                Some(category.image_size())
            }
            Some(ArtworkImageSource::AttachedBlob) => Some(target.image_size()),
            None => known
                .filter(|(iid, _)| *iid == self.iid)
                .map(|(_, category)| category.image_size())
                .or_else(|| {
                    // v1 automatic slots and uploads have a known category contract.
                    // Its Poster/Backdrop pickers are restricted; Thumbnail is cross-slot.
                    (matches!(
                        self.origin,
                        ArtworkOrigin::Automatic | ArtworkOrigin::Uploaded
                    ) || (!source_metadata
                        && target != ArtworkImageCategory::Thumbnail))
                        .then(|| target.image_size())
                }),
        }
    }
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArtworkPresentation {
    pub revision: u64,
    pub poster: Option<ArtworkVariant>,
    pub backdrop: Option<ArtworkVariant>,
    pub thumbnail: Option<ArtworkVariant>,
}
impl ArtworkPresentation {
    /// Response enrichment never becomes durable artwork or journal state.
    pub fn without_image_sources(&self) -> Self {
        let mut value = self.clone();
        for variant in
            [&mut value.poster, &mut value.backdrop, &mut value.thumbnail]
                .into_iter()
                .flatten()
        {
            variant.image_source = None;
        }
        value
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ArtworkSelection {
    Existing { iid: Uuid },
    Upload { upload_id: Uuid },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ArtworkOverride {
    pub source: ArtworkSelection,
    #[serde(default)]
    pub crop: ArtworkCrop,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UpdateArtworkRequest {
    pub command_id: Uuid,
    pub expected_revision: u64,
    pub poster: Option<ArtworkOverride>,
    pub backdrop: Option<ArtworkOverride>,
    pub thumbnail: Option<ArtworkOverride>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArtworkUpload {
    pub upload_id: Uuid,
    pub iid: Uuid,
    pub width: u32,
    pub height: u32,
    pub expires_at: DateTime<Utc>,
}
