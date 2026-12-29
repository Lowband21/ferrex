//! Backups of the server.

use crate::{
    Facts, capital,
    clock::{Clock, many},
};
use ferrex_settings::write_size;
use serde::{Deserialize, Serialize};

/// All backups. A POST makes one now.
pub const BACKUPS: &str = "/api/v1/admin/backups";
/// One of them. GET downloads it and DELETE removes it.
pub const BACKUP: &str = "/api/v1/admin/backups/{name}";
/// Puts the server back to how it was then.
pub const RESTORE: &str = "/api/v1/admin/backups/{name}/restore";
/// Takes a backup from somewhere else, as the body of a POST.
pub const UPLOAD: &str = "/api/v1/admin/backups/upload";
/// Goes on with what is there now, without the backups that are missing.
pub const GO_ON: &str = "/api/v1/admin/backups/go-on";
/// Deletes every account and library, after a backup of them.
pub const START_FROM_NOTHING: &str = "/api/v1/admin/backups/start-from-nothing";

/// What the console knows about backups.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Backups {
    /// The folder they are in.
    pub folder: String,
    /// Why nobody can look into it, as in `does not answer`.
    pub closed: Option<String>,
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

/// The answer to a POST of [`START_FROM_NOTHING`]. Then the server starts
/// again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartedFromNothing {
    /// The backup that was made before.
    pub backup: String,
    /// What it holds.
    pub had: Holds,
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

/// What it means to start from nothing, in short.
pub const NOTHING: &str = "Deletes every account and library, after a backup. \
    Your films and series stay where they are.";

/// What to tell about every backup.
pub const PRIVATE: &str = "It holds password hashes and keys. Keep a copy \
    only where nobody else can read it.";

impl Backups {
    /// Whether there is one, and from when.
    pub fn summary(&self, clock: &Clock) -> String {
        if let Some(why) = &self.closed {
            return format!("{} {why}", self.folder);
        }
        if let Some(busy) = &self.busy {
            return format!(
                "Making a backup · {:.0}%",
                busy.done.clamp(0.0, 1.0) * 100.0
            );
        }
        match self.list.first() {
            Some(last) => {
                format!("The last backup is from {}", clock.say(&last.made_at))
            }
            None => "There is no backup".into(),
        }
    }

    /// `Next one tomorrow at 04:00`.
    pub fn next(&self, clock: &Clock) -> Option<String> {
        let next = clock.say_next(self.next_at.as_ref()?);
        Some(format!("Next one {next}"))
    }

    /// What went wrong lately, and why.
    pub fn trouble(&self, clock: &Clock) -> Option<(String, &str)> {
        if let Some(why) = &self.failed {
            return Some(("The last backup could not be made".into(), why));
        }
        let last = self.restored.as_ref()?;
        let when = clock.say(&last.at);
        let title = format!("The restore from {when} changed nothing");
        Some((title, last.failed.as_ref()?))
    }
}

impl Backup {
    /// Its size. Two digits are enough to compare it with others.
    pub fn size(&self) -> String {
        let mut units = [30, 20, 10].into_iter();
        let unit = units.find(|unit| self.bytes >= 10 << unit);
        write_size(unit.map_or(self.bytes, |unit| self.bytes >> unit << unit))
    }

    /// Why it was made and what is in it, in one line.
    pub fn detail(&self) -> String {
        format!(
            "{}. {}, {} watched",
            self.why.title(),
            many(self.holds.people, "account", "accounts"),
            many(self.holds.watched, "title", "titles"),
        )
    }

    /// What there is to know about it.
    pub fn facts(&self, clock: &Clock) -> Facts {
        let holds = &self.holds;
        let library = format!(
            "{}, {}",
            many(holds.films, "film", "films"),
            many(holds.series, "series", "series"),
        );
        let made_here = format!(
            "{}, {}",
            many(holds.collections, "collection", "collections"),
            many(holds.channels, "channel", "channels"),
        );
        vec![
            ("Made", capital(&clock.say(&self.made_at))),
            ("Why", self.why.title().into()),
            ("Version", self.version.clone()),
            ("Size", self.size()),
            ("People", many(holds.people, "account", "accounts")),
            ("Library", library),
            ("Watched", many(holds.watched, "title", "titles")),
            ("Made here", made_here),
            ("File", self.name.clone()),
            (
                "File check",
                self.problem
                    .clone()
                    .unwrap_or_else(|| "No problem reported".into()),
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_is_short_and_a_failure_is_told() {
        let backup = |bytes| Backup {
            name: "a.tar".into(),
            made_at: "2026-12-25T03:00:00Z".into(),
            why: Why::Schedule,
            bytes,
            version: "1".into(),
            holds: Holds {
                people: 1,
                watched: 2,
                ..Holds::default()
            },
            problem: None,
        };
        let sizes = [900, 48_212_345, 12_884_901_888].map(|b| backup(b).size());
        assert_eq!(sizes, ["900 B", "45 MB", "12 GB"]);
        assert_eq!(backup(1).detail(), "Daily. 1 account, 2 titles watched");

        // Friday, 25 December 2026, 19:58.
        let clock = Clock::new(1_798_225_080_000, 60);
        let mut all = Backups {
            list: vec![backup(1)],
            ..Default::default()
        };
        assert_eq!(all.summary(&clock), "The last backup is from 04:00");
        all.busy = Some(Busy {
            since: clock.written(),
            done: 0.42,
        });
        assert_eq!(all.summary(&clock), "Making a backup · 42%");
        all.busy = None;
        let away = Backups {
            folder: "/disk".into(),
            closed: Some("does not answer".into()),
            ..Default::default()
        };
        assert_eq!(away.summary(&clock), "/disk does not answer");
        assert_eq!(all.trouble(&clock), None);
        let restored = |failed| Restored {
            name: "a.tar".into(),
            at: "2026-12-25T18:00:00Z".into(),
            failed,
        };
        all.restored = Some(restored(None));
        assert_eq!(all.trouble(&clock), None, "a success needs no warning");
        all.restored = Some(restored(Some("The file is damaged".into())));
        let (title, why) = all.trouble(&clock).unwrap();
        assert!(title.ends_with("changed nothing"), "{title}");
        assert_eq!(why, "The file is damaged");
    }
}
