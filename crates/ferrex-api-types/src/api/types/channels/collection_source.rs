//! Negotiated collection-derived programming; evidence never grants authority.
use super::ChannelPolicy;
use crate::api::types::collections::{CollectionId, CollectionKind};
use crate::types::LibraryId;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const COLLECTION_SOURCE_VERSION: u16 = 1;
pub const MAX_SOURCE_MEMBERS: usize = 10_000;
pub const MAX_SOURCE_EXPANSION: usize = 100_000;
pub const MAX_SOURCE_LIBRARIES: usize = 50;
pub const SOURCE_TIMEOUT_SECS: u64 = 5;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CollectionSourceCapability {
    pub version: u16,
    pub complete_source: bool,
    pub max_logical_members: u32,
    pub max_expanded_members: u32,
    pub max_libraries: u16,
    pub resolution_timeout_seconds: u16,
    pub adoption: String,
}
impl CollectionSourceCapability {
    pub fn supports_v1(&self) -> bool {
        self.version == COLLECTION_SOURCE_VERSION
            && self.complete_source
            && self.adoption == "inactive_start_ack_v1"
    }
}
impl<'de> Deserialize<'de> for CollectionSourceCapability {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let version = value
            .get("version")
            .and_then(|v| v.as_u64())
            .and_then(|v| u16::try_from(v).ok())
            .ok_or_else(|| {
                serde::de::Error::custom(
                    "invalid collection source capability version",
                )
            })?;
        if version != COLLECTION_SOURCE_VERSION {
            return Ok(Self {
                version,
                complete_source: false,
                max_logical_members: 0,
                max_expanded_members: 0,
                max_libraries: 0,
                resolution_timeout_seconds: 0,
                adoption: String::new(),
            });
        }
        #[derive(Deserialize)]
        struct V1 {
            complete_source: bool,
            max_logical_members: u32,
            max_expanded_members: u32,
            max_libraries: u16,
            resolution_timeout_seconds: u16,
            adoption: String,
        }
        let supported: V1 =
            serde_json::from_value(value).map_err(serde::de::Error::custom)?;
        Ok(Self {
            version,
            complete_source: supported.complete_source,
            max_logical_members: supported.max_logical_members,
            max_expanded_members: supported.max_expanded_members,
            max_libraries: supported.max_libraries,
            resolution_timeout_seconds: supported.resolution_timeout_seconds,
            adoption: supported.adoption,
        })
    }
}
impl Default for CollectionSourceCapability {
    fn default() -> Self {
        Self {
            version: COLLECTION_SOURCE_VERSION,
            complete_source: true,
            max_logical_members: MAX_SOURCE_MEMBERS as u32,
            max_expanded_members: MAX_SOURCE_EXPANSION as u32,
            max_libraries: MAX_SOURCE_LIBRARIES as u16,
            resolution_timeout_seconds: SOURCE_TIMEOUT_SECS as u16,
            adoption: "inactive_start_ack_v1".into(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CollectionSourceNegotiation {
    pub collection_source_version: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CollectionChannelPreviewRequest {
    pub title: String,
    pub collection_id: CollectionId,
    #[serde(default)]
    pub policy: ChannelPolicy,
}

/// Hashes cover the complete authorized source, before the channel's lineup cap.
/// Evaluation time is observational and excluded from semantic comparison.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CollectionSourceEvidence {
    pub version: u16,
    pub server_id: Uuid,
    pub owner_id: Uuid,
    pub collection_id: CollectionId,
    pub definition_revision: u64,
    pub kind: CollectionKind,
    pub rule_hash: Option<String>,
    pub published_revision: Option<u64>,
    pub policy_revision: i64,
    pub corpus_revision: i64,
    pub libraries: Vec<LibraryId>,
    pub logical_count: u32,
    pub logical_hash: String,
    pub expanded_count: u32,
    pub expansion_hash: String,
    pub programming_hash: String,
    pub expansion_version: u16,
    pub complete: bool,
    pub evaluated_at: i64,
}
impl CollectionSourceEvidence {
    pub fn same_observation(&self, other: &Self) -> bool {
        let mut left = self.clone();
        let mut right = other.clone();
        left.evaluated_at = 0;
        right.evaluated_at = 0;
        left == right
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CollectionSourceState {
    Available,
    Unavailable,
}

/// Negotiated owner-only archive acknowledgement contains no source/media data.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CollectionChannelArchiveReceipt {
    pub channel_id: Uuid,
    pub revision: u64,
    pub archived: bool,
}
