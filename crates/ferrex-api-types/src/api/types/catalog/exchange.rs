//! Portable listening history. A file carries the supplying library's local
//! metadata, never an account, bearer, URI, host directory or playback cursor.
use super::*;

/// Import jobs are explicitly requested and are bounded separately from Browse.
pub const ARCHIVE_BYTES: usize = 16 * 1024 * 1024;
pub const ARCHIVE_TRACKS: usize = 60_000;
pub const ARCHIVE_LISTS: usize = 1024;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListeningArchive {
    pub format: u16,
    pub source: String,
    pub snapshot: Uuid,
    pub recordings: Vec<ListeningRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lists: Vec<ListeningList>,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ListeningRecord {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_track_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recording_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_id: Option<Uuid>,
    /// Optional incoming path, relative to the selected library root. Never
    /// opened by the server. Exports leave this out for every account.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Indexes on a 75 Hz disc clock. A transfer cannot move listeners
    /// between intervals or from a disc to an individual interval.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cue: Option<ListeningInterval>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub artist: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub album: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disc: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track: Option<u16>,
    pub favorite: bool,
    pub rating: u8,
    pub plays: u32,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListeningList {
    pub name: String,
    /// Zero-based indexes into recordings. Occurrences retain their order.
    pub entries: Vec<u32>,
}

fn safe(s: &str, max: usize) -> bool {
    s.len() <= max && !s.chars().any(char::is_control)
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListeningInterval {
    pub first_frame: u64,
    /// The last interval plays to EOF.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_frame: Option<u64>,
}

impl ListeningRecord {
    /// Normalize separators only. No URL interpretation or path traversal.
    pub fn relative(value: &str) -> Option<String> {
        if !safe(value, 4096) || value.contains(':') {
            return None;
        }
        let path = value.replace('\\', "/");
        path.split('/')
            .all(|part| !matches!(part, "" | "." | ".."))
            .then_some(path)
    }

    pub fn valid(&self) -> bool {
        self.rating <= 5
            && self.plays <= 1_000_000_000
            && self.cue.is_none_or(|cue| {
                cue.first_frame <= i64::MAX as u64
                    && cue.after_frame.is_none_or(|end| {
                        end > cue.first_frame && end <= i64::MAX as u64
                    })
            })
            && ![self.release_track_id, self.recording_id, self.release_id]
                .into_iter()
                .flatten()
                .any(|v| v.is_nil())
            && self
                .path
                .as_deref()
                .is_none_or(|p| Self::relative(p).is_some())
            && safe(&self.title, 1536)
            && safe(&self.artist, 512)
            && safe(&self.album, 512)
            && self.disc != Some(0)
            && self.track != Some(0)
            && (self.path.is_some()
                || self.release_track_id.is_some()
                || self.recording_id.is_some()
                || !self.title.trim().is_empty())
    }
}

impl ListeningArchive {
    pub fn valid(&self) -> bool {
        self.format == 1
            && !self.snapshot.is_nil()
            && safe(&self.source, 128)
            && !self.source.trim().is_empty()
            && (1..=ARCHIVE_TRACKS).contains(&self.recordings.len())
            && self.recordings.iter().all(ListeningRecord::valid)
            && self.lists.len() <= ARCHIVE_LISTS
            && self
                .lists
                .iter()
                .try_fold(0_usize, |total, list| {
                    (safe(&list.name, 256)
                        && !list.name.trim().is_empty()
                        && (1..=PLAYLIST_LIMIT).contains(&list.entries.len())
                        && list
                            .entries
                            .iter()
                            .all(|i| (*i as usize) < self.recordings.len()))
                    .then_some(total + list.entries.len())
                })
                .is_some_and(|n| n <= 250_000)
    }
}

/// No field from a file can select another account or grant access to a root.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListeningTransfer {
    pub expected: Scope,
    pub library: LibraryId,
    pub action: ListeningAction,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum ListeningAction {
    ListenBrainz {
        request: ListenRequest,
    },
    Export,
    Preview {
        archive: ListeningArchive,
    },
    Import {
        archive: ListeningArchive,
        check: String,
    },
    Latest,
    Undo {
        snapshot: Uuid,
    },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case", deny_unknown_fields)]
pub enum ListeningResult {
    ListenBrainz {
        status: ListenStatus,
    },
    Export {
        archive: ListeningArchive,
        omitted_lists: u32,
    },
    Preview {
        summary: ImportSummary,
    },
    Imported {
        summary: ImportSummary,
        repeated: bool,
        latest: bool,
    },
    Latest {
        summary: Option<ImportSummary>,
    },
    Undone {
        snapshot: Uuid,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportSummary {
    pub source: String,
    pub snapshot: Uuid,
    pub check: String,
    pub total: u32,
    pub matched: u32,
    pub missing: u32,
    pub ambiguous: u32,
    pub duplicates: u32,
    pub preserved_edits: u32,
    pub preferences: u32,
    pub added_plays: u64,
    pub created_lists: u32,
    pub skipped_lists: u32,
    /// One-based input row numbers. The file stays with the importing user.
    pub exceptions: Vec<u32>,
}
