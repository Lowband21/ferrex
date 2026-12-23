//! Read-only snapshots for the channel directory. An entry carries no
//! programming inputs, delivery tickets, forecasts or session authority.
use super::{MediaID, Uuid};
use serde::{Deserialize, Serialize};

pub const CHANNEL_DIRECTORY_VERSION: u16 = 1;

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelDirectoryEntryV1 {
    pub id: Uuid,
    pub title: String,
    pub revision: u64,
    pub kind: ChannelDirectoryKindV1,
    /// Number of lineup titles or authored personal sources.
    pub count: usize,
    pub archived: bool,
    pub selected: bool,
    pub state: ChannelDirectoryStateV1,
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
