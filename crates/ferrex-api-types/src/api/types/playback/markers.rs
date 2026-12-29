//! Review of regular video, distinct from catalog sidecar corrections.
//! Review data omits paths, chapter text and audio signatures. Auditioning
//! a boundary uses a separate request with streaming permission.

use ferrex_model::playback::cues::PlaybackCues;
pub use ferrex_model::playback::cues::{CueKind, TimingIssue};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SegmentKind {
    Opening,
    Recap,
    Ending,
    Credits,
    ExtraScene,
    Preview,
    Protected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    pub kind: SegmentKind,
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarkerMap {
    pub segments: Vec<Segment>,
    /// The reviewer has checked the complete remainder of this cut.
    pub finish_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    Recurrence,
    Template,
    Image,
    Interruption,
    Uncertain,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    pub segment: Segment,
    pub evidence: Evidence,
    /// Conservative interior, already guarded. The interval can be empty
    /// even if the recurring work is identifiable.
    pub safe: Option<[u64; 2]>,
    pub theme_id: Option<Uuid>,
    pub video: u32,
    pub audio: Option<u32>,
}

/// Local feedback describes only the offered interval and the problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportedTiming {
    pub kind: CueKind,
    pub from_ms: u64,
    pub to_ms: u64,
    pub issue: TimingIssue,
    pub generated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerReview {
    pub file_id: Uuid,
    pub revision: Uuid,
    pub duration_ms: u64,
    pub chapters: Vec<Segment>,
    pub suggestions: Vec<Suggestion>,
    /// Some(empty) suppresses all inherited marks.
    pub saved: Option<MarkerMap>,
    pub can_undo: bool,
    pub changed_cut: bool,
    #[serde(default)]
    pub reports: Vec<ReportedTiming>,
    pub playback: PlaybackCues,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MarkerPolicy {
    /// Use published maps for navigation on this library.
    pub offers: bool,
    /// Resolve an earlier or later finish only when supported by the cut.
    pub completion: bool,
    /// Perform background matching for newly indexed sources.
    pub analyze: bool,
    /// Promote only independently verified placements of a reviewed theme.
    pub use_templates: bool,
    /// Pause work without clearing the last usable results.
    pub paused: bool,
    /// Optional daily maintenance window in UTC. Equal endpoints mean all day.
    pub from_hour: u8,
    pub until_hour: u8,
    /// Disposable recurring-episode features, in MiB per library.
    pub cache_mib: u32,
}

impl Default for MarkerPolicy {
    fn default() -> Self {
        Self {
            offers: true,
            completion: true,
            analyze: false,
            use_templates: false,
            paused: false,
            from_hour: 0,
            until_hour: 0,
            cache_mib: 512,
        }
    }
}

/// A batch in the same library. The cost includes editions outside the search results.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerSeason {
    pub series_id: Uuid,
    pub number: i16,
    pub files: u64,
    pub estimated_read_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub season: Option<MarkerSeason>,
    pub file_id: Uuid,
    pub name: String,
    pub revision: Option<Uuid>,
    pub duration_ms: Option<u64>,
    pub chapters: u32,
    pub recognized: u32,
    pub suggestions: u32,
    pub edited: bool,
    #[serde(default)]
    pub reported: bool,
    pub queued: bool,
    pub failed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerLibrary {
    pub library_id: Uuid,
    pub policy: MarkerPolicy,
    pub files: Vec<MarkerFile>,
    pub next: Option<Uuid>,
    pub total: u64,
    pub with_chapters: u64,
    pub recognized: u64,
    pub with_suggestions: u64,
    #[serde(default)]
    pub reported: u64,
    pub queued: u64,
    pub failed: u64,
    pub cache_bytes: u64,
    pub estimated_read_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanMarkers {
    Chapters,
    Analyze,
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum MarkerChange {
    Preview {
        map: MarkerMap,
    },
    Save {
        map: MarkerMap,
    },
    Undo,
    Reset,
    /// A reviewer has checked the reported jumps and can keep the current map.
    DismissReports,
    /// Propagate only a reviewed opening after independent local verification.
    ApproveTheme {
        start_ms: u64,
        end_ms: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditMarkers {
    pub revision: Uuid,
    pub change: MarkerChange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum MarkerMaintenance {
    Settings {
        policy: MarkerPolicy,
    },
    Scan {
        file_id: Option<Uuid>,
        mode: ScanMarkers,
    },
    /// Confirm the series and season of this exact file again on submission.
    Season {
        file_id: Uuid,
        series_id: Uuid,
        number: i16,
        mode: ScanMarkers,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EdgeRequest {
    pub revision: Uuid,
    pub at_ms: u64,
}

/// A temporary, bounded audition of an edit boundary. No stable asset URL.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerEdge {
    pub file_id: Uuid,
    pub revision: Uuid,
    pub at_ms: u64,
    pub from_ms: u64,
    pub to_ms: u64,
    /// Presentation times and base64 JPEG images.
    pub frames: Vec<(u64, String)>,
    /// Base64 mono WAV.
    pub audio: Option<String>,
}

impl std::fmt::Debug for MarkerEdge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MarkerEdge")
            .field("file_id", &self.file_id)
            .field("at_ms", &self.at_ms)
            .field("count", &self.frames.len())
            .finish_non_exhaustive()
    }
}
