//! Backups of the server.

use serde::{Deserialize, Serialize};

/// All backups. A POST makes one now.
pub const BACKUPS: &str = "/api/v1/admin/backups";
/// One of them. GET downloads it and DELETE removes it.
pub const BACKUP: &str = "/api/v1/admin/backups/{name}";
/// Puts the server back to how it was then.
pub const RESTORE: &str = "/api/v1/admin/backups/{name}/restore";
/// Takes a backup from somewhere else, as the body of a POST.
pub const UPLOAD: &str = "/api/v1/admin/backups/upload";

/// What the console knows about backups.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Backups {
    /// The folder they are in.
    pub folder: String,
    /// When the next one is due, if they are made by themselves.
    pub next_at: Option<String>,
    /// What is being done right now.
    pub busy: Option<Busy>,
    /// Why the last one could not be made.
    pub failed: Option<String>,
    /// How the last restore ended.
    pub restored: Option<Restored>,
    /// All there are, the latest first.
    pub list: Vec<Backup>,
}

/// Something that takes a while.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Busy {
    /// Since when.
    pub since: String,
    /// How far it is, from 0 to 1.
    pub done: f32,
}

/// How a restore ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Restored {
    /// The backup that was restored.
    pub name: String,
    /// When.
    pub at: String,
    /// Why nothing was changed, if it failed.
    pub failed: Option<String>,
}

/// One backup.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Backup {
    /// The name of its file.
    pub name: String,
    /// When it was made.
    pub made_at: String,
    /// Why it was made.
    pub why: Why,
    /// The size of the file in bytes.
    pub bytes: u64,
    /// The version of Ferrex that made it.
    pub version: String,
    /// What is in it.
    pub holds: Holds,
    /// Why it cannot be restored here, if it cannot.
    pub problem: Option<String>,
}

/// Why a backup was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Why {
    /// Its time had come.
    Schedule,
    /// Somebody asked for it.
    Asked,
    /// A new version was about to change the database.
    Update,
    /// A restore was about to replace everything.
    Restore,
    /// It was brought here from somewhere else.
    Uploaded,
    /// Something a newer server knows.
    #[serde(other)]
    Unknown,
}

impl Why {
    /// All that a server makes.
    pub const ALL: [Self; 5] = [
        Self::Schedule,
        Self::Asked,
        Self::Update,
        Self::Restore,
        Self::Uploaded,
    ];

    /// Its part of a file's name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Schedule => "schedule",
            Self::Asked => "asked",
            Self::Update => "update",
            Self::Restore => "restore",
            Self::Uploaded => "uploaded",
            Self::Unknown => "unknown",
        }
    }

    /// What to call it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Schedule => "Daily",
            Self::Asked => "By hand",
            Self::Update => "Before an update",
            Self::Restore => "Before a restore",
            Self::Uploaded => "Uploaded",
            Self::Unknown => "Unknown",
        }
    }
}

/// What a backup has in it, to recognise it by.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
pub struct Holds {
    /// Accounts.
    pub people: u64,
    /// Libraries.
    pub libraries: u64,
    /// Films.
    pub films: u64,
    /// Series.
    pub series: u64,
    /// Films and episodes that somebody started or finished.
    pub watched: u64,
    /// Collections that somebody made.
    pub collections: u64,
    /// Channels.
    pub channels: u64,
}
