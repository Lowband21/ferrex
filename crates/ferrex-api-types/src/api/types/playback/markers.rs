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

/// Worker phases are observations, not a speculative percentage of one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkerStage {
    Reading,
    Chapters,
    Opening,
    Credits,
    Matching,
    Saving,
}

/// A small vocabulary keeps diagnostic data independent of paths and decoder logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkerFailure {
    Source,
    Changed,
    Header,
    Sidecar,
    Decode,
    Opening,
    Credits,
    Storage,
    Timeout,
    Unavailable,
    Interrupted,
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkerKind {
    Import,
    Chapters,
    Analyze,
    Match,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkerWorker {
    Ready,
    Playback,
    Converting,
    Testing,
    OtherWork,
    Storage,
    Offline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkerJobState {
    Waiting,
    Leased,
    Retrying,
    Indexing,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerJobInfo {
    pub file_id: Uuid,
    pub kind: MarkerKind,
    pub state: MarkerJobState,
    pub attempts: u8,
    pub issue: Option<MarkerFailure>,
    pub delay_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerActive {
    pub file_id: Uuid,
    pub name: String,
    pub stage: MarkerStage,
    pub elapsed_secs: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkerScope {
    Library,
    Season,
    File,
}

/// The latest explicit request of each scope, independent of the file filter.
/// A file which was cancelled or superseded never counts as a success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerRun {
    /// Together with scope, identifies a request even if its counts repeat.
    pub requested_at_us: i64,
    pub scope: MarkerScope,
    pub kind: MarkerKind,
    pub total: u64,
    pub completed: u64,
    pub pending: u64,
    pub failed: u64,
    pub elapsed_secs: u64,
    pub carried_over: bool,
}

/// A bounded poll. No catalog-wide pricing or file inspection is necessary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerStatus {
    pub library_id: Uuid,
    pub policy: MarkerPolicy,
    pub worker: MarkerWorker,
    pub active: Option<MarkerActive>,
    /// Present only when the maintenance window is closed.
    pub opens_in_secs: Option<u64>,
    /// Waiting includes freshly submitted and briefly yielded work.
    pub waiting: u64,
    pub leased: u64,
    pub retrying: u64,
    pub indexing: u64,
    pub failed: u64,
    pub next_retry_secs: Option<u64>,
    pub oldest_secs: Option<u64>,
    pub example_issue: Option<MarkerFailure>,
    pub runs: Vec<MarkerRun>,
    /// Visible jobs plus the current file, even when it is off this page.
    pub jobs: Vec<MarkerJobInfo>,
}

impl MarkerStatus {
    pub fn pending(&self) -> u64 {
        self.waiting + self.leased + self.retrying + self.indexing
    }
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
    pub analyzed: bool,
    #[serde(default)]
    pub reported: bool,
    pub queued: bool,
    pub failed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerLibrary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<MarkerStatus>,
    #[serde(default)]
    pub checked: u64,
    #[serde(default)]
    pub analyzed: u64,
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
    /// Change only the pause switch. Never overwrite concurrent schedule edits.
    Pause {
        paused: bool,
    },
    RetryFailed,
    /// Save scheduling and playback choices without changing the live pause.
    Configure {
        policy: MarkerPolicy,
    },
    /// Earlier consoles edit the pause switch on the settings form.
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
