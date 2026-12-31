//! Reversible Music group artwork. Only local library references and
//! short-lived, account-bound uploads are accepted as image sources.
use super::*;

pub const COVER_CHOICES: usize = 12;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MusicCoverRequest {
    pub target: ItemRef,
    pub expected: Scope,
    pub revision: i64,
    pub action: MusicCoverAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum MusicCoverAction {
    Inspect,
    Upload { upload: Uuid },
    Member { item: ItemId, revision: i64 },
    Automatic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MusicCoverSource {
    Missing,
    Library,
    Archive,
    Manual,
}

/// Actionable explanations for library managers. A read does not
/// initiate a lookup or publish any remote image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MusicCoverHint {
    Artist,
    ArchiveOff,
    AwaitScan,
    NeedsRelease,
    CheckMatches,
    Pending,
    RetryLater,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MusicCoverOptions {
    pub target: ItemRef,
    pub revision: i64,
    pub source: MusicCoverSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<MusicCoverHint>,
    pub candidates: Vec<Summary>,
}
