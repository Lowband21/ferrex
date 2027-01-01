//! Home service v1; account preferences are independent of seeded placements.
use super::{collections::CollectionId, discovery::DiscoveryItem};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Creation never changes Home. A separate layout revision places the row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlbumOrder {
    Added,
    Released,
}

impl AlbumOrder {
    pub const fn title(self) -> &'static str {
        match self {
            Self::Added => "Recently added albums",
            Self::Released => "Recently released albums",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlbumCollectionRequest {
    pub library: ferrex_model::LibraryId,
    pub order: AlbumOrder,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumCollection {
    pub collection_id: CollectionId,
    pub title: String,
    pub revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeRowKind {
    ContinueWatching,
    Collection,
    /// Only emitted by explicitly negotiated source-aware Home reads.
    Channels,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeRowState {
    Ready,
    Empty,
    Hidden,
    Unavailable,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeRow {
    pub row_key: String,
    pub kind: HomeRowKind,
    pub title: String,
    pub reason: Option<String>,
    pub collection_id: Option<CollectionId>,
    pub definition_revision: Option<String>,
    pub position: u32,
    pub pinned: bool,
    pub hidden: bool,
    pub state: HomeRowState,
    pub items: Vec<DiscoveryItem>,
    pub evaluated_at: Option<DateTime<Utc>>,
    pub can_copy: bool,
    pub unavailable_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<HomeRowSource>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeAuthority {
    pub policy_revision: i64,
    pub corpus_revision: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeTaste {
    pub supported: bool,
    pub enabled: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeCatalogStatus {
    Unconfigured,
    Ready,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeResponse {
    pub schema_version: u32,
    pub server_id: Uuid,
    pub authority: HomeAuthority,
    pub catalog_status: HomeCatalogStatus,
    pub catalog_revision: String,
    pub layout_revision: i64,
    pub taste: HomeTaste,
    pub rows: Vec<HomeRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestions: Option<HomeSuggestions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_sources: Option<HomeRowSourceSupport>,
    /// Complete owner-managed opaque references; absent is unsupported/unprovided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels_config_v1: Option<HomeChannelsConfigStateV1>,
    /// Bounded recent channel identities, separate from ordinary media progress.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub continue_channel_ids: Vec<Uuid>,
    /// One compact identity per visible channel. Old servers send only IDs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channel_slots: Vec<HomeChannelSlot>,
}

/// Placement and cursor for a display slot, never a playback permit. A summary
/// may use the cursor only while its session ID and revision still match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeChannelSlot {
    pub channel_id: Uuid,
    /// Name available before visible-window programme summaries arrive.
    pub title: String,
    #[serde(
        default,
        deserialize_with = "channel_artwork",
        skip_serializing_if = "Option::is_none"
    )]
    pub poster: Option<super::artwork::ArtworkVariant>,
    #[serde(
        default,
        deserialize_with = "channel_artwork",
        skip_serializing_if = "Option::is_none"
    )]
    pub backdrop: Option<super::artwork::ArtworkVariant>,
    pub kind: super::channels::HomeChannelKindV1,
    pub session_id: Uuid,
    pub session_revision: u64,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    /// Zero-based position among all Resume cards. Absent for shelf-only cards.
    pub continue_index: Option<u32>,
}

// A newer or malformed override must not hide a usable Resume row. Keep the
// editor's request and storage types strict and discard just the unusable art.
fn channel_artwork<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<super::artwork::ArtworkVariant>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(
        serde_json::from_value::<super::artwork::ArtworkVariant>(value)
            .ok()
            .filter(|art| {
                !art.iid.is_nil()
                    && art.crop.is_valid()
                    && art.image_source.is_some()
            }),
    )
}

impl HomeChannelSlot {
    /// A fraction for display only. The summary must match this session and
    /// revision and contain a current programme.
    pub fn progress(&self) -> Option<f32> {
        let duration = self.duration_ms?;
        (self.position_ms > 0 && duration > 0)
            .then(|| self.position_ms.min(duration) as f32 / duration as f32)
    }
}

impl HomeResponse {
    /// Keep media and channel ordinals stable within their source lists. Only
    /// the display index interleaves them. Reject ambiguous or foreign slots.
    pub fn valid_channel_slots(&self, limit: usize) -> bool {
        use std::collections::HashSet;
        if self.channel_slots.is_empty() {
            return true;
        }
        let mut visible: HashSet<_> =
            self.continue_channel_ids.iter().copied().collect();
        let mut media = None;
        for row in &self.rows {
            if row.hidden
                || row.state == HomeRowState::Hidden
                || row.state == HomeRowState::Unavailable
            {
                continue;
            }
            if row.kind == HomeRowKind::ContinueWatching {
                media = Some(row.items.len());
            }
            if let Some(HomeRowSource::Channels { channel_ids, .. }) =
                &row.source
            {
                visible.extend(channel_ids.iter().copied());
            }
        }
        if media.is_none() && !self.continue_channel_ids.is_empty() {
            return false;
        }
        let total = media.unwrap_or(0) + self.continue_channel_ids.len();
        let mut ids = self.continue_channel_ids.iter();
        let mut last = None;
        if self.schema_version != 2 || total > limit {
            return false;
        }
        for slot in &self.channel_slots {
            if !visible.remove(&slot.channel_id)
                || slot.channel_id.is_nil()
                || slot.title.trim().is_empty()
                || slot.session_id.is_nil()
                || slot.duration_ms == Some(0)
            {
                return false;
            }
            if let Some(index) = slot.continue_index {
                if index as usize >= total
                    || last.is_some_and(|i| i >= index)
                    || ids.next() != Some(&slot.channel_id)
                {
                    return false;
                }
                last = Some(index);
            }
        }
        visible.is_empty() && ids.next().is_none()
    }
}
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeQuery {
    #[serde(default)]
    pub include_hidden: bool,
    pub limit: Option<u32>,
    /// Absent is legacy v1. Only Some(2) admits Channels source rows.
    pub sources_version: Option<u32>,
    /// Opt in to distinct channel resume cards; requires sources_version=2.
    pub channel_resume_version: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomePreference {
    pub row_key: String,
    pub hidden: bool,
    pub pinned: bool,
    pub position: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeLayoutRequest {
    pub schema_version: u32,
    pub mutation_id: Uuid,
    pub expected_revision: i64,
    pub expected_catalog_revision: String,
    pub rows: Vec<HomePreference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion_action: Option<HomeSuggestionAction>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeLayoutReceipt {
    pub mutation_id: Uuid,
    pub revision: i64,
    pub catalog_revision: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeLayoutResponse {
    pub schema_version: u32,
    pub layout_revision: i64,
    pub catalog_revision: String,
    pub rows: Vec<HomePreference>,
    pub receipt: HomeLayoutReceipt,
    pub replayed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion_enrollment: Option<HomeSuggestionEnrollment>,
    /// Current configuration with current layout revision, independent of original receipt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels_config_v1: Option<HomeChannelsConfigStateV1>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeCopyRequest {
    pub schema_version: u32,
    pub request_id: Uuid,
    pub expected_catalog_revision: String,
    pub title: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeCopyOutcome {
    Created,
    Replayed,
    Unavailable,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeCopyResponse {
    pub schema_version: u32,
    pub request_id: Uuid,
    pub outcome: HomeCopyOutcome,
    pub collection_id: Option<CollectionId>,
    pub collection_revision: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeSuggestionEnrollment {
    Pending,
    Skipped,
    Configured,
}
impl HomeSuggestionEnrollment {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Skipped => "skipped",
            Self::Configured => "configured",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeSuggestionAction {
    SaveChoices,
    Skip,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeSuggestionsV1 {
    pub version: u32,
    pub enrollment: HomeSuggestionEnrollment,
    pub recommended_row_keys: Vec<String>,
}
/// Unknown versions decode without interpreting their enrollment payload.
/// Only `v1()` grants support for sending a suggestion_action; absence does not.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum HomeSuggestions {
    V1(HomeSuggestionsV1),
    Unsupported { version: u32 },
}
impl HomeSuggestions {
    pub fn new(
        enrollment: HomeSuggestionEnrollment,
        recommended_row_keys: Vec<String>,
    ) -> Self {
        Self::V1(HomeSuggestionsV1 {
            version: 1,
            enrollment,
            recommended_row_keys,
        })
    }
    pub fn v1(&self) -> Option<&HomeSuggestionsV1> {
        match self {
            Self::V1(value) if value.version == 1 => Some(value),
            _ => None,
        }
    }
}
impl<'de> Deserialize<'de> for HomeSuggestions {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let version = value
            .get("version")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| {
                serde::de::Error::custom(
                    "missing or invalid Home suggestions version",
                )
            })?;
        if version == 1 {
            serde_json::from_value(value)
                .map(Self::V1)
                .map_err(serde::de::Error::custom)
        } else {
            Ok(Self::Unsupported { version })
        }
    }
}

/// A source-aware desktop or TV explicitly requests this projection.
/// Earlier builds still get a row of ordinary discovery items.
pub const COLLECTION_MEDIA_HEADER: &str = "x-ferrex-home-collection-media";

/// Zero-based position among the entire ordered row, including ordinary
/// movie references. Repeated titles deliberately have distinct positions.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeCatalogEntry {
    pub position: u16,
    pub summary: super::catalog::Summary,
}

impl HomeRow {
    pub fn catalog_entries(&self) -> &[HomeCatalogEntry] {
        match &self.source {
            Some(HomeRowSource::Collection { catalog, .. }) => catalog,
            _ => &[],
        }
    }

    pub fn displayed_len(&self) -> usize {
        self.items.len() + self.catalog_entries().len()
    }

    /// Resolve one display slot without manufacturing an ordinary media ID.
    pub fn slot(&self, position: usize) -> Option<HomeSlot> {
        if position >= self.displayed_len() {
            return None;
        }
        match self
            .catalog_entries()
            .binary_search_by_key(&position, |entry| {
                usize::from(entry.position)
            }) {
            Ok(at) => Some(HomeSlot::Catalog(at)),
            Err(prior) => position.checked_sub(prior).map(HomeSlot::Video),
        }
    }

    pub fn valid_catalog(&self, limit: usize) -> bool {
        let entries = self.catalog_entries();
        if entries.is_empty() {
            return true;
        }
        self.kind == HomeRowKind::Collection
            && self.state == HomeRowState::Ready
            && matches!(&self.source, Some(HomeRowSource::Collection {
                collection_id, definition_revision, ..
            }) if self.collection_id == Some(*collection_id)
                && !collection_id.0.is_nil()
                && self.definition_revision.as_deref().and_then(|v|v.parse::<u64>().ok()) == Some(*definition_revision))
            && !self.hidden
            && self.displayed_len() <= limit
            && entries
                .windows(2)
                .all(|pair| pair[0].position < pair[1].position)
            && entries.iter().all(|entry| {
                let value = &entry.summary;
                usize::from(entry.position) < self.displayed_len()
                    && value.available
                    && value.known_kind().is_some()
                    && !value.target.library.0.is_nil()
                    && !value.target.item.0.is_nil()
                    && value.revision >= 0
                    && value.cover_revision.is_none_or(|r| r > 0)
                    && !value.title.trim().is_empty()
                    && value.title.len() <= 4096
                    && !value.title.chars().any(char::is_control)
                    && value.byline.as_ref().is_none_or(|s| {
                        s.len() <= 768 && !s.chars().any(char::is_control)
                    })
            })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HomeSlot {
    Video(usize),
    Catalog(usize),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HomeRowSource {
    Operational,
    Channels {
        version: u32,
        /// Ordered currently authorized selection; never a playback permit.
        channel_ids: Vec<Uuid>,
    },
    Catalog {
        definition_revision: String,
    },
    Collection {
        collection_id: CollectionId,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        catalog: Vec<HomeCatalogEntry>,
        definition_revision: u64,
        rule_hash: Option<String>,
        window_limit: Option<u16>,
        membership_fingerprint: Option<String>,
        evaluated_at: DateTime<Utc>,
    },
    #[serde(other)]
    Unsupported,
}
#[derive(Debug, Clone, Serialize)]
pub struct HomeRowSourceSupport {
    pub version: u32,
    #[serde(default)]
    pub max_rows: u32,
    #[serde(default)]
    pub max_attached_collections: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<HomeChannelsCapabilityV1>,
}
impl<'de> Deserialize<'de> for HomeRowSourceSupport {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let version = value
            .get("version")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| {
                serde::de::Error::custom(
                    "missing or invalid Home row sources version",
                )
            })?;
        if version != 1 {
            return Ok(Self {
                version,
                max_rows: 0,
                max_attached_collections: 0,
                channels: None,
            });
        }
        #[derive(Deserialize)]
        struct V1 {
            max_rows: u32,
            max_attached_collections: u32,
            #[serde(default)]
            channels: Option<serde_json::Value>,
        }
        let supported: V1 =
            serde_json::from_value(value).map_err(serde::de::Error::custom)?;
        Ok(Self {
            version,
            max_rows: supported.max_rows,
            max_attached_collections: supported.max_attached_collections,
            channels: supported
                .channels
                .and_then(|value| {
                    serde_json::from_value::<HomeChannelsCapabilityV1>(value)
                        .ok()
                })
                .filter(|c| {
                    c.version == 1
                        && c.read_version == 2
                        && c.layout_version == 2
                        && c.summary_window_limit == 20
                }),
        })
    }
}
impl HomeRowSourceSupport {
    pub fn supports_v1(&self) -> bool {
        self.version == 1
    }
    pub fn supports_sources_v2(&self) -> bool {
        self.supports_v1()
            && self.channels.as_ref().is_some_and(|capability| {
                capability.version == 1
                    && capability.read_version == 2
                    && capability.layout_version == 2
                    && capability.summary_window_limit == 20
            })
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeAttachRequest {
    pub schema_version: u32,
    pub mutation_id: Uuid,
    pub expected_revision: i64,
    pub expected_catalog_revision: String,
    pub collection_id: CollectionId,
    pub rows: Vec<HomePreference>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeDetachRequest {
    pub schema_version: u32,
    pub mutation_id: Uuid,
    pub expected_revision: i64,
    pub expected_catalog_revision: String,
    pub collection_id: CollectionId,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeSourceMutationResponse {
    pub schema_version: u32,
    pub collection_id: CollectionId,
    pub source_present: bool,
    pub layout: HomeLayoutResponse,
}

/// Additive capability; absence/unknown versions never authorize v2 requests.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeChannelsCapabilityV1 {
    pub version: u32,
    pub read_version: u32,
    pub layout_version: u32,
    pub summary_window_limit: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HomeChannelsConfigV1 {
    pub version: u32,
    /// Complete saved selection/order. The summary batch size is not a selection cap.
    pub channel_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HomeChannelsChangeV1 {
    /// Preserve all saved IDs, including currently unavailable ones.
    Keep,
    /// Explicit complete replacement; only newly added IDs require admission.
    Set { channel_ids: Vec<Uuid> },
    /// Remove Home presentation only; never modify channels or progress.
    Remove,
}

/// The same account transaction/revision/receipt, with explicit v2 source awareness.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeLayoutRequestV2 {
    pub schema_version: u32,
    pub mutation_id: Uuid,
    pub expected_revision: i64,
    pub expected_catalog_revision: String,
    pub rows: Vec<HomePreference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion_action: Option<HomeSuggestionAction>,
    pub channels: HomeChannelsChangeV1,
}

/// Preserve the exact legacy DTO and canonical body/hash; no optional v2 fields in it.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum HomeLayoutCommand {
    Legacy(HomeLayoutRequest),
    Sources(HomeLayoutRequestV2),
}

/// Management completeness is independent of the current-authorized display subset.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum HomeChannelsConfigStateV1 {
    NotConfigured,
    Configured {
        config: HomeChannelsConfigV1,
    },
    /// Unknown/malformed projection: keep Home readable, never enable Set editing.
    Unsupported,
}
impl HomeChannelsConfigStateV1 {
    pub fn is_supported(&self) -> bool {
        match self {
            Self::NotConfigured => true,
            Self::Configured { config } => {
                let mut ids = std::collections::HashSet::new();
                config.version == 1
                    && config
                        .channel_ids
                        .iter()
                        .all(|id| !id.is_nil() && ids.insert(*id))
            }
            Self::Unsupported => false,
        }
    }
}
impl<'de> Deserialize<'de> for HomeChannelsConfigStateV1 {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let object = value.as_object();
        let state = value.get("state").and_then(serde_json::Value::as_str);
        let parsed = match state {
            Some("not_configured") if object.is_some_and(|o| o.len() == 1) => {
                Some(Self::NotConfigured)
            }
            Some("configured")
                if object.is_some_and(|o| {
                    o.len() == 2 && o.contains_key("config")
                }) =>
            {
                serde_json::from_value::<HomeChannelsConfigV1>(
                    value["config"].clone(),
                )
                .ok()
                .map(|config| Self::Configured { config })
            }
            _ => None,
        };
        Ok(parsed
            .filter(Self::is_supported)
            .unwrap_or(Self::Unsupported))
    }
}
