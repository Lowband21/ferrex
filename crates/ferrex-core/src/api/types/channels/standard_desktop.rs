//! Additive desktop entries and non-executable, bounded channel summaries.
use super::*;
use crate::domain::watch::CanonicalMediaKey;

pub const STANDARD_DESKTOP_CHANNELS_VERSION: u16 = 1;
pub const HOME_CHANNEL_SUMMARIES_VERSION: u16 = 1;
pub const HOME_CHANNEL_SUMMARIES_MAX: usize = 20;

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandardDesktopChannelsQueryV1 {
    pub version: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StandardDesktopChannelsCapabilityV1 {
    pub version: u16,
    pub presets: Vec<PresetDescriptorV1>,
    pub home_summaries_version: Option<u16>,
    pub independent_selection_version: Option<u16>,
    pub recent_activity_version: Option<u16>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChannelPresetV1 {
    Following,
    FavoriteReruns,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PresetDescriptorV1 {
    pub preset: ChannelPresetV1,
    pub source_order: SourceOrder,
    pub turn_length: TurnLength,
    pub source_defaults: PresetSourceDefaultsV1,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PresetSourceDefaultsV1 {
    pub progress_policy: ChannelProgressPolicy,
    /// Recommendation only. First initialization still requires an explicit
    /// ordinary-position versus beginning choice; retained cursors stay retained.
    pub independent_start: Option<IndependentStart>,
    pub caught_up: CaughtUpBehavior,
    pub collection_processing: CollectionProcessing,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HomeChannelSummariesRequestV1 {
    pub version: u16,
    pub channel_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HomeChannelSummariesV1 {
    pub version: u16,
    pub mode: ChannelMode,
    pub cards: Vec<HomeChannelSummaryV1>,
    pub unavailable_channel_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HomeChannelKindV1 {
    Finite,
    Personal,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HomeChannelServerStateV1 {
    Finite(ChannelSessionStatus),
    Personal(PersonalSessionStatus),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HomeChannelSummaryV1 {
    pub channel_id: Uuid,
    pub kind: HomeChannelKindV1,
    pub title: String,
    pub definition_revision: u64,
    pub session_id: Uuid,
    pub session_revision: u64,
    /// Acknowledged backend state. Native playing status belongs to Runtime.
    pub server_state: HomeChannelServerStateV1,
    pub follow_role: Option<ChannelFollowRole>,
    pub source_count: u16,
    pub future_empty: bool,
    pub current: Option<ChannelSummaryItemV1>,
    pub next_preview: Option<ChannelSummaryItemV1>,
    pub preview_revision: Option<String>,
    pub preview_stale: bool,
}

/// Current-authority display identity, without a ticket, binding or permit.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChannelSummaryItemV1 {
    pub media_id: MediaID,
    pub canonical_media_key: Option<CanonicalMediaKey>,
    /// Episode title; the client adds its current authorized Series/Sxx Eyy subtitle.
    pub title: String,
    pub occurrence_id: Option<Uuid>,
    pub turn_id: Option<Uuid>,
    pub source_id: Option<Uuid>,
}
