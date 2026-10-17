//! Stable entity identity artwork; deliberately independent of playback state.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const ARTWORK_VERSION: u32 = 1;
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
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArtworkVariant {
    pub iid: Uuid,
    pub origin: ArtworkOrigin,
    pub crop: ArtworkCrop,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArtworkPresentation {
    pub revision: u64,
    pub poster: Option<ArtworkVariant>,
    pub backdrop: Option<ArtworkVariant>,
    pub thumbnail: Option<ArtworkVariant>,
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
