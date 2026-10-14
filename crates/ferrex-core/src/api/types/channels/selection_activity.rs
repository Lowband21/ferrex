//! Negotiated independent selection and factual, non-executable channel history.
use super::*;

pub const INDEPENDENT_SELECTION_VERSION: u16 = 1;
pub const CHANNEL_ACTIVITY_VERSION: u16 = 1;
pub const SELECTION_MAX_EDITS: usize = 50;
pub const SELECTION_MAX_WINDOWS: usize = 100;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum IndependentSeriesSelectionV1 {
    All,
    Only { windows: Vec<SeriesEpisodeWindowV1> },
}
impl Default for IndependentSeriesSelectionV1 {
    fn default() -> Self {
        Self::All
    }
}
#[derive(
    Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord,
)]
#[serde(deny_unknown_fields)]
pub struct SeriesEpisodeWindowV1 {
    pub season_number: u16,
    pub first_episode: Option<u16>,
    pub last_episode: Option<u16>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct IndependentSelectionEditV1 {
    pub series_id: MediaID,
    pub expected_selection_revision: u64,
    pub selection: IndependentSeriesSelectionV1,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct QualifiedIndependentSelectionV1 {
    pub canonical_series_key: CanonicalSeriesKey,
    pub selection: IndependentSeriesSelectionV1,
    pub selection_revision: u64,
    pub content_revision: i64,
    pub policy_revision: i64,
    pub series_id: Option<MediaID>,
    pub title: Option<String>,
    pub editable: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct IndependentSelectionsV1 {
    pub version: u16,
    pub channel_id: Uuid,
    pub definition_revision: u64,
    pub items: Vec<QualifiedIndependentSelectionV1>,
    pub next_cursor: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SelectionAwarePersonalPreviewRequestV1 {
    pub version: u16,
    pub preview: PersonalChannelPreviewRequest,
    pub edits: Vec<IndependentSelectionEditV1>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SelectionAwarePersonalPreviewV1 {
    pub version: u16,
    pub channel_id: Option<Uuid>,
    pub expected_definition_revision: Option<u64>,
    pub preview: PersonalChannelPreviewV2,
    pub selections: Vec<QualifiedIndependentSelectionV1>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SelectionActivityQueryV1 {
    pub version: Option<u16>,
    pub personal_channels_version: Option<u16>,
    pub collection_source_version: Option<u16>,
    pub limit: Option<u16>,
    pub cursor: Option<String>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SelectionPreviewQueryV1 {
    pub version: Option<u16>,
    pub personal_channels_version: Option<u16>,
    pub collection_source_version: Option<u16>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChannelActivityKindV1 {
    Played,
    Skipped,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChannelActivityItemV1 {
    pub event_id: Uuid,
    pub recorded_at_ms: i64,
    pub kind: ChannelActivityKindV1,
    pub occurrence_id: Uuid,
    pub viewing_id: Option<Uuid>,
    pub turn_id: Option<Uuid>,
    pub source_id: Option<Uuid>,
    pub item: Option<ChannelSummaryItemV1>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChannelActivityPageV1 {
    pub version: u16,
    pub channel_id: Uuid,
    pub items: Vec<ChannelActivityItemV1>,
    pub next_cursor: Option<String>,
}
