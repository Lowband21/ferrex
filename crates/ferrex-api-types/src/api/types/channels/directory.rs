//! Read-only snapshots for the channel directory. An entry carries no
//! programming inputs, delivery tickets, forecasts or session authority.
use super::{MediaID, Uuid};
use crate::api::types::artwork::ArtworkPresentation;
use serde::{Deserialize, Serialize};

pub const CHANNEL_DIRECTORY_VERSION: u16 = 1;

// As on Home, a future image source or a malformed optional cover must
// not prevent the directory from opening. Keep missing answers distinct
// from a successfully projected set of empty slots.
fn directory_artwork<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<ArtworkPresentation>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    let cover = serde_json::from_value::<ArtworkPresentation>(value).ok();
    Ok(cover.filter(|art| {
        [&art.poster, &art.backdrop, &art.thumbnail]
            .into_iter()
            .flatten()
            .all(|v| {
                !v.iid.is_nil() && v.crop.is_valid() && v.image_source.is_some()
            })
    }))
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelDirectoryQueryV1 {
    pub version: u16,
    pub personal_channels_version: u16,
    pub collection_source_version: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelDirectoryV1 {
    pub version: u16,
    pub entries: Vec<ChannelDirectoryEntryV1>,
}

/// Compact lists and detail responses carry the saved title for a shared
/// run. This is display data, never an executable delivery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelBookmark {
    pub title: String,
    pub position_ms: u64,
}

/// Publication status contains no account identifiers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelAccess {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_bookmark: Option<ChannelBookmark>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_progress: Option<crate::api::types::sharing::ChannelProgress>,
    pub visibility: crate::api::types::sharing::SharingVisibility,
    pub is_owner: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelDirectoryEntryV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<ChannelAccess>,
    pub id: Uuid,
    pub title: String,
    pub revision: u64,
    pub kind: ChannelDirectoryKindV1,
    /// Number of lineup titles or authored personal sources.
    pub count: usize,
    pub archived: bool,
    pub selected: bool,
    pub state: ChannelDirectoryStateV1,
    /// A complete, authorized presentation, even if every slot is empty.
    /// If absent, fall back to the independent artwork endpoint.
    #[serde(
        default,
        deserialize_with = "directory_artwork",
        skip_serializing_if = "Option::is_none"
    )]
    pub artwork: Option<ArtworkPresentation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelDirectoryKindV1 {
    Finite,
    Personal,
    Following,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ChannelDirectoryStateV1 {
    Ready,
    Waiting,
    Exhausted,
    NeedsAttention,
    CollectionUnavailable,
    Current {
        media_id: MediaID,
        title: String,
        position_ms: u64,
        duration_ms: Option<u64>,
    },
}
