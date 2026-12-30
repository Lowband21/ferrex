//! A reviewer authorizes only the release mappings in a recent preview.
//! Individual viewing records, times and user IDs stay on the server.
use super::{ReviewVersion, Uuid};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "form", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProgressSource {
    /// A film or show approval. The cursor is an exclusive aired coordinate.
    Profile {
        place: Uuid,
        stamp: i64,
        after: Option<u32>,
    },
    /// Stored links, including files now missing or waiting for a new
    /// decision. Only explicitly selected entries can be separated.
    Links {
        after: Option<Uuid>,
        selected: Vec<Uuid>,
    },
    /// Published files in one mixed library, in their reviewed revisions.
    Releases { selected: Vec<ReviewVersion> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressChange {
    Merge,
    Separate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgressReview {
    pub library: Uuid,
    pub source: ProgressSource,
    pub change: ProgressChange,
    /// Excluding a proposed mapping produces a new preview.
    #[serde(default)]
    pub excluded: Vec<Uuid>,
    /// Only this separate request may perform the operation.
    pub confirm: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressPreview {
    pub change: ProgressChange,
    pub ticket: Option<Uuid>,
    pub applied: bool,
    pub viewers: u64,
    pub rows: Vec<ProgressImpact>,
    /// The next page requires a separate decision.
    pub after: Option<ProgressSource>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressImpact {
    pub item: Uuid,
    /// Other confirmed cuts included in the same row.
    pub additional: Vec<Uuid>,
    pub name: String,
    pub destination: Option<String>,
    pub skipped: Option<String>,
    pub viewers: u64,
    /// Total completed plays across accounts on each side. The same
    /// merged count is shown on each linked copy, never summed twice.
    pub counts_before: [u64; 2],
    pub counts_after: [u64; 2],
    pub completed_here: u64,
    pub completed_there: u64,
    pub gained: u64,
    pub lost: u64,
    pub bookmarks: u64,
    pub both_bookmarked: u64,
    pub excluded: bool,
}
