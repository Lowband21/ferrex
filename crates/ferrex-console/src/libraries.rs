//! Libraries: what is in them, where their files are, and how scans go.

use crate::{
    Facts, Mood, capital,
    clock::{Clock, count, lasting, many},
    machine::scaled,
    meanwhile::{follow, merged},
};
use ferrex_api_types::api::types::catalog::AnimeLookup;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, mem};
use uuid::Uuid;

/// Every library. A POST with a [`New`] adds one.
pub const LIBRARIES: &str = "/api/v1/admin/libraries";
/// One of them. PUT with a [`Wanted`] changes it, and DELETE forgets it.
pub const LIBRARY: &str = "/api/v1/admin/libraries/{id}";
/// Does something about its scan. The body is an [`Order`].
pub const SCAN: &str = "/api/v1/admin/libraries/{id}/scan";
/// Forgets everything in it and scans it from the start.
pub const RESET: &str = "/api/v1/admin/libraries/{id}/reset";
/// The folders in a folder of the server. `?in=` names it.
pub const FOLDERS: &str = "/api/v1/admin/folders";
/// A deleted library that is added again within so many days is the same one
/// for everybody.
pub const REMEMBERED_DAYS: u32 = 30;

/// Every library, and the disks they are on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Libraries {
    /// Additional choices advertised by the server at startup.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub presets: Vec<Kind>,
    /// The server accepts per-library TMDB settings on a new Anime library.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub anime_lookup: bool,
    /// Titles can come from elsewhere, so a library can do without a folder.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_sources: bool,
    /// This server accepts MusicBrainz lookups for a new Music library.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub music_lookup: bool,
    /// Per-scan counts, excluded from optimistic library edits.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub music_progress: Vec<MusicProgress>,
    /// The libraries, by name.
    pub all: Vec<Library>,
    /// The disks with their files.
    pub disks: Vec<Disk>,
}

/// Aggregate results recorded for a scan. The library form never sends them
/// with an edit. Only the Review page can compare evidence and publish a match.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MusicProgress {
    /// Authorized Music library.
    pub library: Uuid,
    /// The saved MusicBrainz setting for this library.
    pub enabled: bool,
    /// A scan has finished with lookups enabled.
    pub ready: bool,
    /// When the scan finished on the server.
    pub completed: Option<String>,
    /// Published albums in this library.
    pub total: u64,
    /// Albums with a published front cover, including local and manual artwork.
    pub illustrated: u64,
    /// Chosen editions.
    pub matched: u64,
    /// Explicit decisions to retain local tags.
    pub kept: u64,
    /// Comparisons awaiting a decision.
    pub review: u64,
    /// Comparisons scheduled to retry.
    pub waiting: u64,
    /// Earliest time any of the retries becomes eligible.
    pub retry: Option<String>,
    /// The reason for that retry when available. No titles or provider strings.
    pub diagnostic:
        Option<ferrex_api_types::api::types::catalog::music_review::Diagnostic>,
}

impl MusicProgress {
    /// A compact summary for both consoles and the library editor.
    pub fn matching(&self) -> String {
        if !self.enabled {
            return "MusicBrainz matching is off".into();
        }
        if !self.ready {
            return "Matching starts after the next completed scan".into();
        }
        if self.total == 0 {
            return "No albums in this scan".into();
        }
        let mut parts = vec![format!("{} matched", count(self.matched))];
        for (n, word) in [
            (self.review, "in Review"),
            (self.kept, "kept local"),
            (self.waiting, "waiting to retry"),
        ] {
            if n > 0 {
                parts.push(format!("{} {word}", count(n)));
            }
        }
        let unchecked = [self.matched, self.review, self.kept, self.waiting]
            .into_iter()
            .fold(self.total, u64::saturating_sub);
        if unchecked > 0 {
            parts.push(format!("{} unchecked", count(unchecked)));
        }
        parts.join(" · ")
    }

    /// Cover availability is independent of identification.
    pub fn artwork(&self) -> String {
        format!(
            "Album covers · {} of {}",
            count(self.illustrated),
            count(self.total)
        )
    }

    /// The due time is a lower bound. A shared provider cooldown can
    /// postpone the request, including when several albums are already due.
    pub fn next(&self, clock: &Clock) -> Option<String> {
        if !self.enabled || !self.ready || self.waiting == 0 {
            return None;
        }
        let when = self.retry.as_ref()?;
        let due = clock.read(when)?.timestamp_millis() <= clock.now_ms();
        let mut reason = self
            .diagnostic
            .as_ref()
            .map(|status| {
                let mut status = status.clone();
                status.retry_at = None;
                crate::review::albums::describe(&status)
            })
            .unwrap_or_else(|| "MusicBrainz".into());
        if due {
            reason.push_str(" · Ready to retry when the service is available");
        } else {
            reason.push_str(" · Eligible to retry ");
            reason.push_str(&clock.say_next(when));
        }
        Some(reason)
    }
}

/// One library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Library {
    /// Its id.
    pub id: Uuid,
    /// Live TV publishes each recording here without scanning a folder.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recordings: bool,
    /// Its name.
    pub name: String,
    /// What is in it.
    pub kind: Kind,
    /// Whether the server looks into its folders at all.
    pub on: bool,
    /// Whether it notices at once when files come and go.
    pub watches: bool,
    /// Anime matching on an existing film or series library, if offered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anime: Option<bool>,
    /// Only shown for an Anime library on servers offering this choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lookup: Option<AnimeLookup>,
    /// Per-library MusicBrainz search. An older server omits this setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music_lookup: Option<bool>,
    /// Whether it is looked through again and again.
    pub regular: bool,
    /// How often, in minutes, if it is.
    pub every_minutes: u32,
    /// Where its files are.
    pub folders: Vec<Folder>,
    /// How many films or series it has.
    pub titles: u64,
    /// How many episodes, if it has series.
    pub episodes: u64,
    /// How large its files are together.
    pub bytes: u64,
    /// Files and folders that no scan could use.
    pub problems: u64,
    /// Titles that could be wrong.
    #[serde(default)]
    pub doubtful: u64,
    /// The scan that is going on.
    pub scan: Option<Scan>,
    /// Scans that ended, the latest first.
    pub ended: Vec<Ended>,
    /// Everybody who sees it, by name.
    pub people: Vec<Person>,
}

/// What a library has in it.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// One film after the other.
    #[default]
    Films,
    /// Series with their seasons and episodes.
    Series,
    /// Recordings and their optional videos.
    Music,
    /// Films and episodes with anime matching.
    Anime,
}

/// Where files of a library are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    /// Its path on the server.
    pub path: String,
    /// Why it cannot be used at the moment, as in `is missing`.
    pub wrong: Option<String>,
    /// How large the files are that the library has from there.
    pub bytes: u64,
    /// The disk it is on, by its place in [`Libraries::disks`].
    pub disk: Option<usize>,
}

/// A disk with files of a library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disk {
    /// Where the server finds it.
    pub place: String,
    /// How much fits on it, in bytes.
    pub size: u64,
    /// How much of that is free.
    pub free: u64,
}

/// Somebody who sees a library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    /// Their account.
    pub id: Uuid,
    /// Their name.
    pub name: String,
}

/// A scan that is going on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scan {
    /// Whether it gets on.
    pub state: State,
    /// Since when.
    pub since: String,
    /// Folders that it has looked into.
    pub done: u64,
    /// Folders that it knows of so far.
    pub total: u64,
    /// Where it is.
    pub now: Option<String>,
    /// What it could not use so far.
    pub problems: u64,
}

/// Whether a scan gets on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// It is about to begin.
    Waiting,
    /// It gets on.
    Running,
    /// Somebody made it wait.
    Paused,
}

/// A scan that is over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ended {
    /// How it ended.
    pub how: How,
    /// Whether somebody asked for it. Otherwise it was time for it.
    pub asked: bool,
    /// When it began.
    pub began: String,
    /// When it ended.
    pub at: String,
    /// Folders that it looked into.
    pub folders: u64,
    /// Those where nothing had changed, if it counted them.
    pub unchanged: Option<u64>,
    /// What it could not use.
    pub problems: u64,
    /// Why it failed.
    pub why: Option<String>,
    /// How many in a row came to the same.
    pub times: u32,
}

/// How a scan ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    /// It got through.
    Done,
    /// Somebody stopped it.
    Stopped,
    /// It could not go on.
    Failed,
}

/// What somebody wants of a scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Order {
    /// To look through the library now.
    Start,
    /// To wait where it is.
    Pause,
    /// To go on from there.
    Resume,
    /// To end, with whatever it has found so far.
    Stop,
}

/// A library as somebody wants it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wanted {
    /// Its name.
    pub name: String,
    /// What is in it. It stays what it was at first.
    pub kind: Kind,
    /// Where its files are.
    pub folders: Vec<String>,
    /// Whether the server looks into them at all.
    pub on: bool,
    /// Whether it notices at once when files come and go.
    pub watches: bool,
    /// Anime matching on an existing film or series library, if offered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anime: Option<bool>,
    /// Only shown for an Anime library on servers offering this choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lookup: Option<AnimeLookup>,
    /// Per-library MusicBrainz search. An older server omits this setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music_lookup: Option<bool>,
    /// Whether it is looked through again and again.
    pub regular: bool,
    /// How often, in minutes.
    pub every_minutes: u32,
    /// The library as whoever changes it saw it. The server refuses the
    /// change if it is another one by now. An older console does not tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<Seen>,
}

/// A library that somebody adds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct New {
    /// What it is like.
    #[serde(flatten)]
    pub library: Wanted,
    /// Whether to scan it at once. An older console does not tell, and wants
    /// it. With regular scans, the first one is due at once anyway.
    #[serde(default = "yes")]
    pub scan: bool,
}

fn yes() -> bool {
    true
}

/// What somebody sees of a library who changes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    /// Its name.
    pub name: String,
    /// Where its files are.
    pub folders: Vec<String>,
    /// Whether the server looks into them at all.
    pub on: bool,
    /// Whether it notices at once when files come and go.
    pub watches: bool,
    /// Anime matching on an existing film or series library, if offered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anime: Option<bool>,
    /// Only shown for an Anime library on servers offering this choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lookup: Option<AnimeLookup>,
    /// Per-library MusicBrainz search. An older server omits this setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music_lookup: Option<bool>,
    /// Whether it is looked through again and again.
    pub regular: bool,
    /// How often, in minutes.
    pub every_minutes: u32,
}

/// A folder of the server with the folders in it, to choose one from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    /// Its path.
    pub path: String,
    /// The folder it is in, unless nothing outside may be looked at.
    pub above: Option<String>,
    /// The names of the folders in it.
    pub folders: Vec<String>,
    /// How many folders there are besides those, if it has very many.
    #[serde(default)]
    pub more: u64,
    /// How many files are directly in it.
    pub files: u64,
}

impl Libraries {
    /// The ordinary form stays usable against servers predating presets.
    pub fn choices(&self) -> impl Iterator<Item = Kind> + '_ {
        Kind::ALL.into_iter().chain(
            [Kind::Music, Kind::Anime]
                .into_iter()
                .filter(|kind| self.presets.contains(kind)),
        )
    }

    /// Libraries that could be scanned now.
    pub fn idle(&self) -> impl Iterator<Item = &Library> {
        self.all.iter().filter(|one| one.orders() == [Order::Start])
    }

    /// `3 libraries with 14 TB`.
    pub fn summary(&self) -> String {
        if self.all.is_empty() {
            return "There is no library yet".into();
        }
        let bytes = self.all.iter().map(|one| one.bytes).sum();
        let all = many(self.all.len() as u64, "library", "libraries");
        match bytes {
            0 => all,
            bytes => format!("{all} with {}", size(bytes)),
        }
    }

    /// The library with this id.
    pub fn library(&self, id: Uuid) -> Option<&Library> {
        self.all.iter().find(|one| one.id == id)
    }

    /// Match only the saved setting and an enabled Music library.
    pub fn progress(&self, id: Uuid) -> Option<&MusicProgress> {
        let library = self.library(id)?;
        if library.kind != Kind::Music || !library.on {
            return None;
        }
        self.music_progress.iter().find(|p| {
            p.library == id && Some(p.enabled) == library.music_lookup
        })
    }

    /// The disk that a folder is on.
    pub fn disk_of(&self, folder: &Folder) -> Option<&Disk> {
        self.disks.get(folder.disk?)
    }

    /// What is on a disk, from the left: how large the files of each library
    /// are, and then everything else. Libraries without files there are left
    /// out.
    pub fn parts(&self, disk: usize) -> Vec<Part> {
        let libraries = self.all.iter().map(|one| {
            let folders = one.folders.iter();
            let here = folders.filter(|folder| folder.disk == Some(disk));
            (
                one.name.clone(),
                here.map(|folder| folder.bytes).sum::<u64>(),
            )
        });
        let mut parts: Vec<_> = libraries
            .filter(|(_, bytes)| *bytes > 0)
            .map(|(name, bytes)| Part {
                name: Some(name),
                bytes,
            })
            .collect();
        parts.sort_by_key(|part| std::cmp::Reverse(part.bytes));
        let known: u64 = parts.iter().map(|part| part.bytes).sum();
        let used = self.disks.get(disk).map_or(0, Disk::used);
        let bytes = used.saturating_sub(known);
        if bytes > 0 {
            parts.push(Part { name: None, bytes });
        }
        parts
    }
}

impl Libraries {
    /// All disks as if they were one, and what is on it.
    pub fn together(&self) -> (Disk, Vec<Part>) {
        let sum = |of: fn(&Disk) -> u64| self.disks.iter().map(of).sum();
        let whole = Disk {
            place: String::new(),
            size: sum(|disk| disk.size),
            free: sum(|disk| disk.free),
        };
        let mut parts: Vec<Part> = Vec::new();
        for part in (0..self.disks.len()).flat_map(|at| self.parts(at)) {
            match parts.iter_mut().find(|known| known.name == part.name) {
                Some(known) => known.bytes += part.bytes,
                None => parts.push(part),
            }
        }
        // Everything else comes last.
        parts.sort_by_key(|part| {
            (part.name.is_none(), std::cmp::Reverse(part.bytes))
        });
        (whole, parts)
    }

    /// `/mnt/media is almost full`, if a disk is.
    pub fn crowded(&self) -> Option<String> {
        let full = self.disks.iter().find(|disk| disk.is_full())?;
        Some(format!("{} is almost full", full.place))
    }
}

/// Something that takes room on a disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// The library, unless it is everything else.
    pub name: Option<String>,
    /// How much room.
    pub bytes: u64,
}

impl Part {
    /// `Films, 5.1 TB`.
    pub fn say(&self) -> String {
        let name = self.name.as_deref().unwrap_or("Other files");
        format!("{name}, {}", size(self.bytes))
    }
}

impl Disk {
    /// How much is on it, in bytes.
    pub fn used(&self) -> u64 {
        self.size.saturating_sub(self.free)
    }

    /// How full it is, from 0 to 1.
    pub fn share(&self) -> f32 {
        self.used() as f32 / self.size.max(1) as f32
    }

    /// `2.4 TB of 14 TB are free`.
    pub fn room(&self) -> String {
        format!("{} of {} are free", size(self.free), size(self.size))
    }

    /// Whether films will soon no longer fit.
    pub fn is_full(&self) -> bool {
        // A film is seldom larger than that.
        self.free < 100 << 30 && self.share() > 0.9
    }
}

impl Kind {
    /// Always available, including on older servers.
    pub const ALL: [Self; 2] = [Self::Films, Self::Series];

    /// What to call it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Films => "Films",
            Self::Series => "Series",
            Self::Music => "Music",
            Self::Anime => "Anime",
        }
    }

    /// How the folders in it should look.
    pub fn help(self) -> &'static str {
        match self {
            Self::Music => {
                "Choose folders with songs, albums and optional music videos. Tags set album and track order."
            }
            Self::Anime => {
                "Keep films and episodes together. Group each series in its own folder. After scanning, approve new releases in Review."
            }
            Self::Films => {
                "Each film in a folder of its own, such as Dune (2021)"
            }
            Self::Series => {
                "Each series in a folder with its seasons, such as \
                 Dark (2017)/Season 1"
            }
        }
    }
}

impl Library {
    /// What somebody sees of it who changes it.
    pub fn seen(&self) -> Seen {
        let folders = self.folders.iter().map(|folder| folder.path.clone());
        Seen {
            name: self.name.clone(),
            folders: folders.collect(),
            on: self.on,
            watches: self.watches,
            anime: self.anime,
            lookup: self.lookup,
            music_lookup: self.music_lookup,
            regular: self.regular,
            every_minutes: self.every_minutes,
        }
    }

    /// `1,204 films` or `87 series`.
    pub fn titles(&self) -> String {
        match self.kind {
            Kind::Films => many(self.titles, "film", "films"),
            Kind::Series => many(self.titles, "series", "series"),
            Kind::Music => many(self.titles, "recording", "recordings"),
            Kind::Anime => many(self.titles, "title", "titles"),
        }
    }

    /// `1,204 films, 5.1 TB` or `87 series with 3,411 episodes, 9.2 TB`.
    pub fn holds(&self) -> String {
        let titles = match self.kind {
            Kind::Films | Kind::Music => self.titles(),
            Kind::Series | Kind::Anime => {
                let episodes = many(self.episodes, "episode", "episodes");
                format!("{} with {episodes}", self.titles())
            }
        };
        match self.bytes {
            0 => titles,
            bytes => format!("{titles}, {}", size(bytes)),
        }
    }

    /// What to say where its folders would be, if it has none.
    pub fn without_folders(&self) -> Option<&'static str> {
        let words = "It has none. All of its titles come from sources.";
        (!self.recordings && self.folders.is_empty()).then_some(words)
    }

    /// What is wrong with its folders: `/mnt/a is missing`.
    pub fn trouble(&self) -> Option<String> {
        let wrong = self.folders.iter().filter_map(|folder| {
            Some(format!("{} {}", folder.path, folder.wrong.as_ref()?))
        });
        let wrong: Vec<_> = wrong.collect();
        (self.on && !wrong.is_empty()).then(|| wrong.join(", "))
    }

    /// How it is, in a line.
    pub fn status(&self, clock: &Clock) -> (String, Mood) {
        if self.recordings {
            return ("Managed under Live TV. Finished recordings appear automatically.".into(),Mood::Quiet);
        }
        if let Some(scan) = &self.scan {
            return scan.status();
        }
        if !self.on {
            let words = "It is switched off, so nothing new is found";
            return (words.into(), Mood::Quiet);
        }
        if self.folders.is_empty() {
            let words = "It has no folder, only titles from sources";
            return (words.into(), Mood::Quiet);
        }
        if let Some(trouble) = self.trouble() {
            return (trouble, Mood::Wrong);
        }
        match self.ended.first() {
            None => ("It has not been scanned yet".into(), Mood::Quiet),
            Some(last) => last.status(clock),
        }
    }

    /// How it is in two words, where there is room for no more.
    pub fn brief(&self, clock: &Clock) -> (String, Mood) {
        if self.recordings {
            return ("Live TV".into(), Mood::Quiet);
        }
        match (&self.scan, self.ended.first()) {
            (Some(scan), _) if scan.state == State::Paused => {
                (format!("Paused at {}%", scan.percent()), Mood::Quiet)
            }
            (Some(scan), _) => {
                (format!("Scanning, {}%", scan.percent()), Mood::Busy)
            }
            _ if !self.on => ("Switched off".into(), Mood::Quiet),
            _ if self.folders.is_empty() => {
                ("From sources".into(), Mood::Quiet)
            }
            _ if self.trouble().is_some() => {
                let wrong = self.folders.iter().filter(|f| f.wrong.is_some());
                let folders = many(wrong.count() as u64, "folder", "folders");
                (format!("{folders} cannot be used"), Mood::Wrong)
            }
            (None, None) => ("Not scanned yet".into(), Mood::Quiet),
            (None, Some(last)) => match last.how {
                How::Done => {
                    (format!("Scanned {}", clock.say(&last.at)), Mood::Quiet)
                }
                How::Stopped => ("Scan stopped".into(), Mood::Quiet),
                How::Failed => ("Scan failed".into(), Mood::Wrong),
            },
        }
    }

    /// What the scan looks at, without the part of the path that all its
    /// folders share.
    pub fn looks_at(&self) -> Option<&str> {
        let now = self.scan.as_ref()?.now.as_deref()?;
        let folders = self.folders.iter().map(|one| one.path.as_str());
        let mut rest = folders.filter_map(|path| now.strip_prefix(path));
        let rest = rest.find_map(|rest| rest.strip_prefix('/'));
        Some(rest.filter(|rest| !rest.is_empty()).unwrap_or(now))
    }

    /// `14 files or folders could not be used`.
    pub fn problems(&self) -> Option<String> {
        let some = many(self.problems, "file or folder", "files or folders");
        (self.problems > 0).then(|| format!("{some} could not be used"))
    }

    /// What can be done about its scan, the first thing first.
    pub fn orders(&self) -> &'static [Order] {
        if self.recordings {
            return &[];
        }
        match self.scan.as_ref().map(|scan| scan.state) {
            // Without a folder there is nothing to look into.
            None if self.on && !self.folders.is_empty() => &[Order::Start],
            None => &[],
            Some(State::Paused) => &[Order::Resume, Order::Stop],
            Some(_) => &[Order::Pause, Order::Stop],
        }
    }

    /// What there is to know about it.
    pub fn facts(&self) -> Facts {
        let holds = ("Holds", capital(&self.holds()));
        let seen_by = ("Seen by", self.seen_by());
        if self.recordings {
            return vec![holds, seen_by];
        }
        if self.folders.is_empty() {
            let never = "Never, it has no folder".to_owned();
            return vec![holds, ("Is scanned", never), seen_by];
        }
        let regular = match (self.on, self.regular) {
            (false, _) => "Never, it is switched off".into(),
            (_, false) => "Only when somebody asks".into(),
            (_, true) => every(self.every_minutes),
        };
        let found = match self.on && self.watches {
            true => "Found at once",
            false => "Found by the next scan",
        };
        vec![
            holds,
            ("Is scanned", regular),
            ("New files", found.into()),
            seen_by,
        ]
    }

    fn seen_by(&self) -> String {
        let names: Vec<_> =
            self.people.iter().map(|one| one.name.as_str()).collect();
        match names.len() {
            0 => "Nobody".into(),
            1..=4 => names.join(", "),
            more => format!("{} and {} more", names[..3].join(", "), more - 3),
        }
    }
}

/// `Every 15 minutes`, `Every hour`.
pub(crate) fn every(minutes: u32) -> String {
    match minutes {
        1 => "Every minute".into(),
        60 => "Every hour".into(),
        1_440 => "Every day".into(),
        more if more % 1_440 == 0 => format!("Every {} days", more / 1_440),
        more if more % 60 == 0 => format!("Every {} hours", more / 60),
        more => format!("Every {more} minutes"),
    }
}

impl Scan {
    /// How far it is, from 0 to 1. Nobody knows at first.
    pub fn share(&self) -> Option<f32> {
        (self.total > 0).then(|| self.done as f32 / self.total as f32)
    }

    /// The same in parts of a hundred.
    pub fn percent(&self) -> u8 {
        (self.share().unwrap_or(0.0) * 100.0) as u8
    }

    /// `Scanning, 312 of 1,204 folders`.
    pub fn status(&self) -> (String, Mood) {
        let far = format!(
            "{} of {}",
            count(self.done),
            many(self.total, "folder", "folders"),
        );
        match (self.state, self.total) {
            (State::Waiting, _) => ("The scan begins".into(), Mood::Busy),
            (State::Running, 0) => ("Looking for folders".into(), Mood::Busy),
            (State::Running, _) => (format!("Scanning, {far}"), Mood::Busy),
            (State::Paused, _) => (format!("Paused at {far}"), Mood::Quiet),
        }
    }
}

impl Ended {
    /// `Scanned 5 minutes ago`.
    pub fn status(&self, clock: &Clock) -> (String, Mood) {
        let ago = clock.ago(&self.at);
        match self.how {
            How::Done => (format!("Scanned {ago}"), Mood::Quiet),
            How::Stopped => {
                (format!("The scan was stopped {ago}"), Mood::Quiet)
            }
            How::Failed => (format!("The scan failed {ago}"), Mood::Wrong),
        }
    }

    /// `Asked for, took 4 minutes`. Several that came to the same are told
    /// as one.
    pub fn title(&self, clock: &Clock) -> String {
        if self.times > 1 {
            let since = clock.since(&self.began);
            return format!(
                "{} regular scans {since}",
                count(self.times.into())
            );
        }
        let who = if self.asked { "Asked for" } else { "Regular" };
        let took = clock.read(&self.began).zip(clock.read(&self.at));
        let took = took.map(|(began, at)| (at - began).num_seconds().max(0));
        match took {
            Some(took) => {
                format!("{who}, took {}", lasting(took.unsigned_abs()))
            }
            None => who.into(),
        }
    }

    /// `12 of 1,204 folders changed`, or `2 problems, 12 folders changed`.
    /// What went wrong comes first, since the end of a long line can be out
    /// of sight.
    pub fn detail(&self) -> String {
        let mut said = Vec::new();
        if let (How::Failed, Some(why)) = (self.how, &self.why) {
            said.push(capital(why));
        }
        if self.problems > 0 {
            said.push(many(self.problems, "problem", "problems"));
        }
        let folders = |some| many(some, "folder", "folders");
        let all = folders(self.folders);
        let changed = |same: u64| self.folders.saturating_sub(same);
        said.push(match self.unchanged.map(changed) {
            None => all,
            Some(0) => format!("{all}, nothing changed"),
            Some(some) if self.problems > 0 => {
                format!("{} changed", folders(some))
            }
            Some(some) => format!("{} of {all} changed", count(some)),
        });
        said.join(", ")
    }
}

impl Order {
    /// The word on its button.
    pub fn word(self) -> &'static str {
        match self {
            Self::Start => "Scan now",
            Self::Pause => "Pause",
            Self::Resume => "Go on",
            Self::Stop => "Stop",
        }
    }
}

impl Place {
    /// The path of a folder in it.
    pub fn inside(&self, name: &str) -> String {
        let slash = if self.path.ends_with('/') { "" } else { "/" };
        format!("{}{slash}{name}", self.path)
    }

    /// `12 folders, 3 files`.
    pub fn holds(&self) -> String {
        let folders = self.folders.len() as u64 + self.more;
        let folders = many(folders, "folder", "folders");
        format!("{folders}, {}", many(self.files, "file", "files"))
    }
}

/// How large something is, with as many digits as people compare.
pub fn size(bytes: u64) -> String {
    scaled(bytes as f64, 1024.0, "B")
}

/// What somebody types about a library, a new one or one that is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    /// The library, unless it is a new one.
    pub id: Option<Uuid>,
    /// Its name. It follows the kind until somebody changes it.
    pub name: String,
    typed_name: bool,
    /// What is in it. It can only be chosen for a new one.
    pub kind: Kind,
    /// Where its files are.
    pub folders: Vec<String>,
    /// A path that somebody types instead of choosing it.
    pub path: String,
    /// The folder that is looked at to choose one.
    pub place: Option<Place>,
    /// Whether the server looks into the folders at all.
    pub on: bool,
    /// Whether it notices at once when files come and go.
    pub watches: bool,
    /// A present value lets the operator change this profile.
    pub anime: Option<bool>,
    /// Only shown for an Anime library on servers offering this choice.
    pub lookup: Option<AnimeLookup>,
    /// Per-library MusicBrainz search when available.
    pub music_lookup: Option<bool>,
    /// Whether it is looked through again and again.
    pub regular: bool,
    /// How often, in minutes, as somebody types it.
    pub every_minutes: String,
    /// Whether a new one is scanned at once.
    pub now: bool,
    /// Whether titles can come from sources.
    from_sources: bool,
    /// What this began with: the library, or what a new one starts as.
    began: Seen,
    /// Whether the library is another one by now, as the server says.
    pub(crate) behind: bool,
    /// Why it was not saved, or why a folder cannot be looked at.
    pub wrong: Option<String>,
    /// Whether it is on its way to the server.
    pub sending: bool,
}

/// Something that changes a [`Draft`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// Its name.
    Name(String),
    /// What is in it.
    Kind(Kind),
    /// A path was typed.
    Path(String),
    /// Takes a folder.
    Take(String),
    /// Leaves a folder out again.
    Leave(String),
    /// Whether the server looks into the folders at all.
    On(bool),
    /// Whether it notices at once when files come and go.
    Watches(bool),
    /// Choose how to interpret new anime releases.
    Anime(bool),
    /// Enable TMDB in Review for this Anime library.
    Tmdb(bool),
    /// Allow artist and album searches during Music scans.
    MusicBrainz(bool),
    /// Verify new Anime releases with TMDB during scans.
    Verify(bool),
    /// Fetch posters and backdrops for a verified title.
    Artwork(bool),
    /// Whether it is looked through again and again.
    Regular(bool),
    /// How often, in minutes.
    Every(String),
    /// Whether a new one is scanned at once.
    Now(bool),
}

/// A provider choice displayed in the normal library form.
pub struct LookupControl {
    /// Label beside the toggle.
    pub name: &'static str,
    /// What is shared with the provider when enabled.
    pub help: &'static str,
    /// Current value in this draft.
    pub on: bool,
    /// Apply a change through the same editor on both consoles.
    pub edit: fn(bool) -> Edit,
}

impl Draft {
    /// Display only the lookups offered for this library family.
    pub fn lookup_controls(&self) -> Vec<LookupControl> {
        if let Some(on) = self.music_lookup.filter(|_| self.kind == Kind::Music)
        {
            return vec![LookupControl {
                name: "Match albums with MusicBrainz during scans",
                help: "Send the release ID or the artist and album names to MusicBrainz. Ferrex compares tracks and durations locally. Uncertain matches go to Review.",
                on,
                edit: Edit::MusicBrainz,
            }];
        }
        let Some(choice) = self.lookup.filter(|_| self.kind == Kind::Anime)
        else {
            return Vec::new();
        };
        let mut options = vec![LookupControl {
            name: "Use TMDB in Review",
            help: "Check titles and episode orders with the server’s key from Settings → Metadata. A manual check sends the title or ID you choose.",
            on: choice.enabled(),
            edit: Edit::Tmdb,
        }];
        if choice.enabled() {
            options.push(LookupControl{
                name:"Match during scans",
                help:"Send titles, years and IDs from this library to TMDB. Publish only a verified match. Other releases wait in Review.",
                on:choice.automatic(),edit:Edit::Verify,
            });
            options.push(LookupControl{
                name:"Download posters and backdrops",
                help:"Request missing pictures from TMDB’s image service during lookups. Local and pinned pictures take priority.",
                on:choice.artwork(),edit:Edit::Artwork,
            });
        }
        options
    }

    /// A new library.
    pub fn new() -> Self {
        let kind = Kind::Films;
        let began = Seen {
            name: kind.title().into(),
            folders: Vec::new(),
            on: true,
            watches: true,
            anime: None,
            lookup: None,
            music_lookup: None,
            regular: true,
            every_minutes: 60,
        };
        Self::begin(kind, began)
    }

    /// Only offer matching before the first scan when the operator
    /// enabled the family and the server advertises the setting.
    pub(crate) fn presets(mut self, all: Option<&Libraries>) -> Self {
        self.from_sources = all.is_some_and(|list| list.from_sources);
        if self.id.is_none()
            && all.is_some_and(|list| {
                list.music_lookup && list.presets.contains(&Kind::Music)
            })
        {
            self.began.music_lookup = Some(false);
            if self.kind == Kind::Music {
                self.music_lookup = Some(false);
            }
        }
        if self.id.is_none()
            && all.is_some_and(|list| list.presets.contains(&Kind::Anime))
        {
            self.began.anime = Some(false);
            if all.is_some_and(|list| list.anime_lookup) {
                self.began.lookup = Some(AnimeLookup::Local);
                if self.kind == Kind::Anime {
                    self.lookup = self.began.lookup;
                }
            }
            if matches!(self.kind, Kind::Films | Kind::Series) {
                self.anime = Some(false);
            }
        }
        self
    }

    /// A library that is there.
    pub fn of(one: &Library) -> Self {
        Self {
            id: Some(one.id),
            typed_name: true,
            ..Self::begin(one.kind, one.seen())
        }
    }

    /// A new one for a folder that is known already.
    pub(crate) fn with(kind: Kind, folder: String) -> Self {
        let mut draft = Self::new();
        draft.edit(Edit::Kind(kind));
        draft.edit(Edit::Take(folder));
        // Nobody has typed that.
        draft.began.folders.clone_from(&draft.folders);
        draft
    }

    fn begin(kind: Kind, began: Seen) -> Self {
        Self {
            id: None,
            name: began.name.clone(),
            typed_name: false,
            kind,
            folders: began.folders.clone(),
            path: String::new(),
            place: None,
            on: began.on,
            watches: began.watches,
            anime: began.anime,
            lookup: began.lookup,
            music_lookup: began.music_lookup,
            regular: began.regular,
            every_minutes: began.every_minutes.to_string(),
            now: true,
            from_sources: false,
            began,
            behind: false,
            wrong: None,
            sending: false,
        }
    }

    /// The words above it.
    pub fn title(&self) -> String {
        match self.id {
            None => "New library".into(),
            Some(_) => format!("Change {}", self.began.name),
        }
    }

    /// What nobody has saved yet, if anything was typed or chosen.
    pub(crate) fn unsaved(&self) -> Option<String> {
        let was = &self.began;
        // Nobody minds which of the folders comes first.
        let set = |all: &[String]| -> BTreeSet<String> {
            all.iter().cloned().collect()
        };
        let changed = !self.path.trim().is_empty()
            || self.typed_name && self.name != was.name
            || set(&self.folders) != set(&was.folders)
            || self.on != was.on
            || self.watches != was.watches
            || self.anime != was.anime
            || self.kind == Kind::Anime && self.lookup != was.lookup
            || self.kind == Kind::Music
                && self.music_lookup != was.music_lookup
            || self.regular != was.regular
            || self.every_minutes != was.every_minutes.to_string()
            || self.may_wait() && !self.now;
        changed.then(|| match self.id {
            None => "The new library".into(),
            Some(_) => format!("What you changed about {}", was.name),
        })
    }

    /// Whether somebody can choose that it is scanned at once. With regular
    /// scans, the first one is due at once.
    pub fn may_wait(&self) -> bool {
        self.id.is_none() && self.on && !self.regular
    }

    /// Whether a new one is scanned at once.
    pub(crate) fn is_scanned(&self) -> bool {
        let is_due = self.on && (self.now || !self.may_wait());
        is_due && !self.folders.is_empty()
    }

    /// Whether it can be saved without a folder: a new one for films or
    /// series once there is a source, and one that has had none all along.
    fn does_without(&self) -> bool {
        let is_fit = matches!(self.kind, Kind::Films | Kind::Series);
        match self.id {
            None => self.from_sources && is_fit,
            Some(_) => self.began.folders.is_empty(),
        }
    }

    /// Somebody else changed the library, and this has to go on from there.
    /// What was typed or chosen here stays, and all the rest follows.
    pub(crate) fn catch_up(&mut self, all: &Libraries) {
        // The first source may be there only since the form is open.
        self.from_sources = all.from_sources;
        let now = self.id.and_then(|id| all.library(id)).map(Library::seen);
        let (true, Some(now)) = (self.behind, now) else {
            return;
        };
        self.behind = false;
        let was = mem::replace(&mut self.began, now.clone());
        let every = |seen: &Seen| seen.every_minutes.to_string();
        follow(&mut self.every_minutes, &every(&was), every(&now));
        follow(&mut self.on, &was.on, now.on);
        follow(&mut self.watches, &was.watches, now.watches);
        if now.anime.is_none() {
            self.anime = None;
        } else {
            follow(&mut self.anime, &was.anime, now.anime);
        }
        if now.music_lookup.is_none() {
            self.music_lookup = None;
        } else {
            follow(&mut self.music_lookup, &was.music_lookup, now.music_lookup);
        }
        if now.lookup.is_none() {
            self.lookup = None;
        } else {
            follow(&mut self.lookup, &was.lookup, now.lookup);
        }
        follow(&mut self.regular, &was.regular, now.regular);
        let mine = mem::take(&mut self.folders);
        self.folders = merged(mine, &was.folders, &now.folders);
        follow(&mut self.name, &was.name, now.name);
    }

    /// Takes in what somebody typed or chose. While it is being saved it takes
    /// nothing, because the form closes after that.
    pub fn edit(&mut self, edit: Edit) {
        if self.sending {
            return;
        }
        self.wrong = None;
        match edit {
            Edit::Name(name) => {
                self.typed_name = !name.is_empty();
                self.name = name;
            }
            Edit::Kind(kind) => {
                if self.id.is_none() {
                    self.kind = kind;
                    self.music_lookup = if kind == Kind::Music {
                        self.music_lookup.or(self.began.music_lookup)
                    } else {
                        None
                    };
                    self.lookup = if kind == Kind::Anime {
                        self.lookup.or(self.began.lookup)
                    } else {
                        None
                    };
                    self.anime = match kind {
                        Kind::Films | Kind::Series => {
                            self.anime.or(self.began.anime)
                        }
                        Kind::Music | Kind::Anime => None,
                    };
                }
                if !self.typed_name {
                    self.name = kind.title().into();
                }
            }
            Edit::Path(path) => self.path = path,
            Edit::Take(path) => self.take(&path),
            Edit::Leave(path) => self.folders.retain(|one| *one != path),
            Edit::On(on) => self.on = on,
            Edit::Watches(watches) => self.watches = watches,
            Edit::Anime(on) => self.anime = self.anime.map(|_| on),
            Edit::MusicBrainz(on) if self.kind == Kind::Music => {
                self.music_lookup = self.music_lookup.map(|_| on);
            }
            Edit::MusicBrainz(_) => {}
            Edit::Tmdb(on) => {
                self.lookup = self.lookup.map(|v| match (on, v.enabled()) {
                    (false, _) => AnimeLookup::Local,
                    (true, false) => AnimeLookup::Review,
                    _ => v,
                })
            }
            Edit::Verify(on) => {
                if let Some(v) = self.lookup.filter(|v| v.enabled()) {
                    self.lookup = Some(AnimeLookup::tmdb(on, v.artwork()));
                }
            }
            Edit::Artwork(on) => {
                if let Some(v) = self.lookup.filter(|v| v.enabled()) {
                    self.lookup = Some(AnimeLookup::tmdb(v.automatic(), on));
                }
            }
            Edit::Regular(regular) => self.regular = regular,
            Edit::Every(minutes) => self.every_minutes = minutes,
            Edit::Now(now) => self.now = now,
        }
    }

    fn take(&mut self, path: &str) {
        let path = path.trim();
        let path = match path.trim_end_matches('/') {
            // The whole computer.
            "" if !path.is_empty() => "/",
            path => path,
        };
        if !path.starts_with('/') {
            self.wrong = Some("A folder of the server begins with /".into());
            return;
        }
        // What is in a folder that was chosen would be there twice.
        let outer = self.folders.iter().find(|one| holds(one, path));
        if let Some(outer) = outer {
            self.wrong = Some(format!("{outer} is chosen already"));
            return;
        }
        self.folders.retain(|one| !holds(path, one));
        self.folders.push(path.to_owned());
        self.path.clear();
        self.place = None;
    }

    /// What to know about the folders as they are chosen now.
    pub fn about_folders(&self) -> Option<String> {
        if self.folders.is_empty() && self.does_without() {
            let words = "Without a folder, only titles from sources get in, \
                         and there is nothing to scan.";
            return Some(words.into());
        }
        self.leaving()
    }

    /// What it means that somebody has left folders out.
    fn leaving(&self) -> Option<String> {
        let was = self.began.folders.iter().map(String::as_str);
        let stays = |was: &str| self.folders.iter().any(|one| holds(one, was));
        let gone: Vec<_> = was.filter(|was| !stays(was)).collect();
        // A new library has no titles yet.
        if gone.is_empty() || self.id.is_none() {
            return None;
        }
        let gone = gone.join(" and ");
        Some(if self.on {
            format!(
                "Titles that are only in {gone} leave this library after a while. Their files stay where they are."
            )
        } else {
            // Nothing is scanned, so nothing leaves.
            format!(
                "Titles that are only in {gone} stay in this library until it is kept up to date again."
            )
        })
    }

    /// What to send, or what is still missing.
    pub fn wanted(&self) -> Result<Wanted, &'static str> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("Give it a name");
        }
        if !self.path.trim().is_empty() {
            return Err("Add the folder that you typed, or clear it");
        }
        if self.folders.is_empty() && !self.does_without() {
            return Err("Choose at least one folder");
        }
        let minutes = self.every_minutes.trim().parse::<u32>();
        let minutes = minutes.ok().filter(|one| (1..=43_200).contains(one));
        let every_minutes = match (minutes, self.regular) {
            (Some(minutes), _) => minutes,
            (None, false) => 60,
            (None, true) => {
                return Err("Choose from 1 minute to 43,200, which is a month");
            }
        };
        Ok(Wanted {
            name: name.to_owned(),
            kind: self.kind,
            folders: self.folders.clone(),
            on: self.on,
            watches: self.watches,
            anime: self.anime.filter(|&on| self.id.is_some() || on),
            lookup: self.lookup.filter(|_| self.kind == Kind::Anime),
            music_lookup: self
                .music_lookup
                .filter(|_| self.kind == Kind::Music),
            regular: self.regular,
            every_minutes,
            seen: self.id.map(|_| self.began.clone()),
        })
    }
}

/// Whether a folder is another one, or around it.
fn holds(outer: &str, path: &str) -> bool {
    let rest = path.strip_prefix(outer);
    rest.is_some_and(|rest| {
        rest.is_empty() || rest.starts_with('/') || outer == "/"
    })
}

impl Default for Draft {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> Library {
        Library {
            id: Uuid::from_u128(1),
            name: "Films".into(),
            kind: Kind::Films,
            recordings: false,
            on: true,
            watches: true,
            anime: None,
            lookup: None,
            music_lookup: None,
            regular: true,
            every_minutes: 60,
            folders: vec![Folder {
                path: "/mnt/films".into(),
                wrong: None,
                bytes: 5 << 40,
                disk: Some(0),
            }],
            titles: 1_204,
            episodes: 0,
            bytes: 5 << 40,
            problems: 0,
            doubtful: 0,
            scan: None,
            ended: Vec::new(),
            people: Vec::new(),
        }
    }

    fn ended(how: How) -> Ended {
        Ended {
            how,
            asked: true,
            began: "2026-12-25T18:40:00Z".into(),
            at: "2026-12-25T18:44:10Z".into(),
            folders: 1_210,
            unchanged: Some(1_198),
            problems: 2,
            why: None,
            times: 1,
        }
    }

    #[test]
    fn a_library_says_how_it_is() {
        // Friday, 25 December 2026, 19:58 in a place one hour ahead of UTC.
        let clock = Clock::new(1_798_225_080_000, 60);
        let mut one = library();
        assert_eq!(one.holds(), "1,204 films, 5.0 TB");
        assert_eq!(one.status(&clock).0, "It has not been scanned yet");
        one.ended = vec![ended(How::Done)];
        assert_eq!(one.status(&clock).0, "Scanned 13 minutes ago");
        assert_eq!(one.ended[0].title(&clock), "Asked for, took 4 minutes");
        let detail = "2 problems, 12 folders changed";
        assert_eq!(one.ended[0].detail(), detail);

        one.folders[0].wrong = Some("is missing".into());
        let trouble = ("/mnt/films is missing".to_owned(), Mood::Wrong);
        assert_eq!(one.status(&clock), trouble);
        one.scan = Some(Scan {
            state: State::Running,
            since: clock.written(),
            done: 312,
            total: 1_204,
            now: None,
            problems: 0,
        });
        let (words, mood) = one.status(&clock);
        assert_eq!(words, "Scanning, 312 of 1,204 folders");
        assert_eq!(one.brief(&clock).0, "Scanning, 25%");
        let scan = one.scan.as_mut().unwrap();
        scan.now = Some("/mnt/films/Dune (2021)".into());
        assert_eq!(one.looks_at(), Some("Dune (2021)"));
        assert_eq!(
            (mood, one.orders()),
            (Mood::Busy, [Order::Pause, Order::Stop].as_slice(),)
        );
        one.scan = None;
        one.on = false;
        assert_eq!(one.trouble(), None, "nobody looks there");
        assert_eq!(one.orders(), []);
    }

    #[test]
    fn live_tv_owns_recording_libraries_even_without_folders() {
        let clock = Clock::new(1_798_225_080_000, 60);
        let mut one = library();
        one.folders.clear();
        one.recordings = true;
        assert_eq!(one.brief(&clock).0, "Live TV");
        assert!(one.status(&clock).0.contains("Live TV"));
        assert!(one.without_folders().is_none());
        assert!(one.orders().is_empty());
        let facts: Vec<_> = one.facts().into_iter().map(|one| one.0).collect();
        assert_eq!(facts, ["Holds", "Seen by"]);
    }

    #[test]
    fn a_library_without_a_folder_has_nothing_to_scan() {
        let clock = Clock::new(1_798_225_080_000, 60);
        let mut one = library();
        one.folders.clear();
        one.bytes = 0;
        let (words, mood) = one.status(&clock);
        assert_eq!(words, "It has no folder, only titles from sources");
        assert_eq!((mood, one.brief(&clock).1), (Mood::Quiet, Mood::Quiet));
        assert!(one.without_folders().is_some());
        let facts: Vec<_> = one.facts().into_iter().map(|one| one.0).collect();
        assert_eq!(facts, ["Holds", "Is scanned", "Seen by"]);
        let all = Libraries {
            all: vec![one],
            ..Libraries::default()
        };
        assert_eq!(all.idle().count(), 0, "a scan would find nothing");
        assert_eq!(all.summary(), "1 library");
    }

    #[test]
    fn scans_that_came_to_the_same_are_told_as_one() {
        let clock = Clock::new(1_798_225_080_000, 60);
        let mut one = ended(How::Done);
        (one.times, one.asked, one.unchanged) = (96, false, Some(1_210));
        one.problems = 0;
        assert_eq!(one.title(&clock), "96 regular scans since 19:40");
        assert_eq!(one.detail(), "1,210 folders, nothing changed");
    }

    #[test]
    fn add_library_only_offers_enabled_presets() {
        let mut libraries = Libraries::default();
        assert_eq!(libraries.choices().collect::<Vec<_>>(), Kind::ALL);
        libraries.presets = vec![Kind::Anime, Kind::Music, Kind::Music];
        assert_eq!(
            libraries.choices().collect::<Vec<_>>(),
            [Kind::Films, Kind::Series, Kind::Music, Kind::Anime]
        );
        let mut draft = Draft::new();
        draft.edit(Edit::Kind(Kind::Music));
        assert_eq!(draft.name, "Music");
        draft.edit(Edit::Name("Library for the house".into()));
        draft.edit(Edit::Kind(Kind::Anime));
        assert_eq!(draft.name, "Library for the house");
        let mut draft = Draft::new().presets(Some(&libraries));
        draft.edit(Edit::Take("/library".into()));
        assert_eq!(draft.anime, Some(false));
        assert!(draft.wanted().unwrap().anime.is_none());
        draft.edit(Edit::Anime(true));
        draft.edit(Edit::Kind(Kind::Series));
        assert_eq!(draft.wanted().unwrap().anime, Some(true));
        draft.edit(Edit::Kind(Kind::Anime));
        assert!(draft.anime.is_none());
        draft.edit(Edit::Kind(Kind::Films));
        assert_eq!(draft.anime, Some(false));
    }

    #[test]
    fn musicbrainz_progress_is_localized_and_cover_counts_are_independent() {
        use crate::review::music::{Diagnostic, Stage, Status};
        let mut problem = Diagnostic::new(Stage::Release, Status::ProviderBusy);
        problem.http_status = Some(503);
        let mut one = library();
        one.kind = Kind::Music;
        one.music_lookup = Some(true);
        one.on = true;
        let id = one.id;
        let mut all = Libraries {
            all: vec![one],
            music_progress: vec![MusicProgress {
                library: id,
                ready: true,
                enabled: true,
                total: 12,
                illustrated: 11,
                matched: 3,
                kept: 1,
                review: 2,
                waiting: 4,
                retry: Some("1970-01-01T01:25:00Z".into()),
                completed: None,
                diagnostic: Some(problem),
            }],
            ..Default::default()
        };
        let report = all.progress(id).unwrap();
        assert_eq!(
            report.matching(),
            "3 matched · 2 in Review · 1 kept local · 4 waiting to retry · 2 unchecked"
        );
        assert_eq!(report.artwork(), "Album covers · 11 of 12");
        let wait = report.next(&Clock::new(0, 60)).unwrap();
        assert!(
            wait.contains("Release lookup")
                && wait.contains("HTTP 503")
                && wait.contains("02:25"),
            "{wait}"
        );
        assert!(
            report
                .next(&Clock::new(6_000_000, 60))
                .unwrap()
                .contains("Ready to retry")
        );
        all.all[0].music_lookup = Some(false);
        assert!(all.progress(id).is_none());
        let mut old = serde_json::to_value(&all).unwrap();
        old.as_object_mut().unwrap().remove("music_progress");
        let read: Libraries = serde_json::from_value(old).unwrap();
        assert!(read.music_progress.is_empty());
    }

    #[test]
    fn album_search_is_off_initially_and_does_not_follow_a_change_of_kind() {
        let mut shelves = Libraries {
            presets: vec![Kind::Music],
            // A source provider is independent of album identification.
            from_sources: true,
            ..Default::default()
        };
        let mut old = Draft::new().presets(Some(&shelves));
        old.edit(Edit::Kind(Kind::Music));
        old.edit(Edit::MusicBrainz(true));
        assert!(old.lookup_controls().is_empty());
        assert_eq!(old.music_lookup, None);
        shelves.music_lookup = true;
        let mut draft = Draft::new().presets(Some(&shelves));
        draft.edit(Edit::Take("/music".into()));
        draft.edit(Edit::Kind(Kind::Music));
        let controls = draft.lookup_controls();
        assert_eq!(controls.len(), 1);
        assert!(!controls[0].on);
        draft.edit((controls[0].edit)(true));
        assert_eq!(draft.wanted().unwrap().music_lookup, Some(true));
        draft.edit(Edit::Kind(Kind::Series));
        assert!(draft.lookup_controls().is_empty());
        assert_eq!(draft.wanted().unwrap().music_lookup, None);
        draft.edit(Edit::Kind(Kind::Music));
        assert_eq!(draft.wanted().unwrap().music_lookup, Some(false));
        let mut music = library();
        music.kind = Kind::Music;
        music.music_lookup = Some(false);
        let mut form = Draft::of(&music);
        assert!(form.unsaved().is_none());
        form.edit(Edit::MusicBrainz(true));
        assert!(form.unsaved().is_some());
        let edit = form.wanted().unwrap();
        assert_eq!(edit.seen.unwrap().music_lookup, Some(false));
        assert_eq!(edit.music_lookup, Some(true));
    }

    #[test]
    fn catalog_review_lookup_is_an_explicit_choice_per_library() {
        let mut shelves = Libraries {
            presets: vec![Kind::Anime],
            ..Default::default()
        };
        let mut older = Draft::new().presets(Some(&shelves));
        older.edit(Edit::Kind(Kind::Anime));
        older.edit(Edit::Verify(true));
        assert!(older.lookup_controls().is_empty());
        shelves.anime_lookup = true;
        let mut form = Draft::new().presets(Some(&shelves));
        assert!(form.lookup_controls().is_empty());
        form.edit(Edit::Take("/animation".into()));
        form.edit(Edit::Kind(Kind::Anime));
        assert_eq!(form.lookup_controls().len(), 1);
        form.edit(Edit::Verify(true));
        assert_eq!(form.wanted().unwrap().lookup, Some(AnimeLookup::Local));
        let open = form.lookup_controls()[0].edit;
        form.edit(open(true));
        assert_eq!(form.wanted().unwrap().lookup, Some(AnimeLookup::Review));
        assert_eq!(form.lookup_controls().len(), 3);
        form.edit(Edit::Artwork(true));
        assert_eq!(
            form.wanted().unwrap().lookup,
            Some(AnimeLookup::ReviewArtwork)
        );
        form.edit(Edit::Verify(true));
        assert_eq!(
            form.wanted().unwrap().lookup,
            Some(AnimeLookup::AutomaticArtwork)
        );
        form.edit(Edit::Tmdb(false));
        form.edit(Edit::Tmdb(true));
        assert_eq!(form.wanted().unwrap().lookup, Some(AnimeLookup::Review));
        form.edit(Edit::Kind(Kind::Music));
        assert!(form.lookup_controls().is_empty());
        assert!(form.wanted().unwrap().lookup.is_none());
        form.edit(Edit::Kind(Kind::Anime));
        assert_eq!(form.wanted().unwrap().lookup, Some(AnimeLookup::Local));
    }

    #[test]
    fn a_disk_says_what_is_on_it() {
        let mut series = library();
        series.name = "Series".into();
        (series.bytes, series.folders[0].bytes) = (7 << 40, 7 << 40);
        let disk = Disk {
            place: "/mnt".into(),
            size: 14 << 40,
            free: 1 << 40,
        };
        let all = Libraries {
            all: vec![library(), series],
            disks: vec![disk],
            ..Libraries::default()
        };
        assert_eq!(all.summary(), "2 libraries with 12 TB");
        let parts = all.parts(0);
        let said: Vec<_> = parts.iter().map(Part::say).collect();
        let expected =
            ["Series, 7.0 TB", "Films, 5.0 TB", "Other files, 1.0 TB"];
        assert_eq!(said, expected);
        assert_eq!(all.disks[0].room(), "1.0 TB of 14 TB are free");
        assert_eq!(all.crowded(), None);
        let (whole, together) = all.together();
        assert_eq!((whole.size, together), (14 << 40, parts));
        assert!(!all.disks[0].is_full(), "that is many films");
    }

    #[test]
    fn a_form_goes_on_from_what_somebody_else_saved() {
        let mut all = Libraries {
            all: vec![library()],
            ..Libraries::default()
        };
        let one = &mut all.all[0];
        let [mut untouched, mut draft] = [Draft::of(one), Draft::of(one)];
        draft.edit(Edit::Take("/mnt/new".into()));
        draft.edit(Edit::Every("90".into()));
        one.name = "Cinema".into();
        one.folders[0].path = "/mnt/moved".into();
        (one.watches, one.every_minutes) = (false, 30);
        for form in [&mut untouched, &mut draft] {
            form.behind = true;
            form.catch_up(&all);
        }
        assert_eq!(untouched, Draft::of(&all.all[0]));
        let expected = Wanted {
            name: "Cinema".into(),
            kind: Kind::Films,
            folders: vec!["/mnt/new".into(), "/mnt/moved".into()],
            on: true,
            watches: false,
            anime: None,
            lookup: None,
            music_lookup: None,
            regular: true,
            every_minutes: 90,
            seen: Some(all.all[0].seen()),
        };
        assert_eq!(draft.wanted(), Ok(expected));
    }

    #[test]
    fn only_what_somebody_typed_or_chose_can_be_lost() {
        let mut draft = Draft::new();
        draft.edit(Edit::Kind(Kind::Series));
        assert_eq!(draft.unsaved(), None, "it is one press");
        for edit in [Edit::Regular(false), Edit::Now(false)] {
            draft.edit(edit);
            assert!(draft.unsaved().is_some());
        }
        draft.edit(Edit::Regular(true));
        assert_eq!(draft.unsaved(), None, "it begins at once anyway");
        draft.edit(Edit::Path("/mnt".into()));
        assert_eq!(draft.unsaved().as_deref(), Some("The new library"));
        let mut draft = Draft::of(&library());
        assert_eq!((draft.unsaved(), draft.may_wait()), (None, false));
        draft.edit(Edit::Regular(false));
        assert!(!draft.may_wait(), "it was scanned long ago");
        let said = "What you changed about Films";
        assert_eq!(draft.unsaved().as_deref(), Some(said));
        draft.edit(Edit::Regular(true));
        assert_eq!(draft.unsaved(), None, "it is as it was");
        // An older console does not say when to scan.
        let wanted = serde_json::to_string(&draft.wanted().unwrap()).unwrap();
        let new: New = serde_json::from_str(&wanted).unwrap();
        assert_eq!((new.library, new.scan), (draft.wanted().unwrap(), true));
    }

    #[test]
    fn a_form_says_what_leaves_with_a_folder() {
        let mut draft = Draft::of(&library());
        assert_eq!(draft.leaving(), None);
        draft.edit(Edit::Take("/mnt/new".into()));
        draft.edit(Edit::Leave("/mnt/films".into()));
        let one = "Titles that are only in /mnt/films leave this library";
        assert!(draft.leaving().unwrap().starts_with(one));
        draft.edit(Edit::On(false));
        let off = "Titles that are only in /mnt/films stay in this library";
        assert!(draft.leaving().unwrap().starts_with(off));
        draft.edit(Edit::On(true));
        // All of it is in the folder around it.
        draft.edit(Edit::Take("/mnt".into()));
        assert_eq!(draft.leaving(), None);

        let mut seen = library();
        for path in ["/mnt/more", "/mnt/last"] {
            let first = seen.folders[0].clone();
            let path = path.into();
            seen.folders.push(Folder { path, ..first });
        }
        let mut draft = Draft::of(&seen);
        for path in ["/mnt/films", "/mnt/more"] {
            draft.edit(Edit::Leave(path.into()));
        }
        let two = "Titles that are only in /mnt/films and /mnt/more leave";
        assert!(draft.leaving().unwrap().starts_with(two));
        // A library that is not there yet has nothing.
        let mut new = Draft::new();
        new.edit(Edit::Take("/mnt/films".into()));
        new.edit(Edit::Leave("/mnt/films".into()));
        assert_eq!(new.leaving(), None);
    }

    #[test]
    fn a_library_does_without_a_folder_once_there_is_a_source() {
        let needs_one = Err("Choose at least one folder");
        let mut all = Libraries::default();
        let mut draft = Draft::new().presets(Some(&all));
        assert_eq!((draft.wanted(), draft.about_folders()), (needs_one, None));
        // Somebody connects one while the form is open.
        all.from_sources = true;
        draft.catch_up(&all);
        assert!(draft.wanted().is_ok() && draft.about_folders().is_some());
        assert!(!draft.is_scanned(), "there is nothing to look into");
        draft.edit(Edit::Kind(Kind::Music));
        assert!(draft.wanted().is_err(), "sources have films and series");
        draft.edit(Edit::Kind(Kind::Series));
        draft.edit(Edit::Take("/mnt/series".into()));
        assert_eq!((draft.is_scanned(), draft.about_folders()), (true, None));

        // Whoever takes the last folder out would lose what is in it.
        let mut one = library();
        let mut draft = Draft::of(&one);
        draft.catch_up(&all);
        draft.edit(Edit::Leave("/mnt/films".into()));
        assert!(draft.wanted().is_err());
        one.folders.clear();
        let draft = Draft::of(&one);
        assert!(draft.wanted().is_ok() && draft.about_folders().is_some());
    }

    #[test]
    fn a_new_library_needs_a_folder_and_no_folder_is_there_twice() {
        let mut draft = Draft::new();
        draft.edit(Edit::Kind(Kind::Series));
        assert_eq!(draft.name, "Series", "a name to begin with");
        assert_eq!(draft.wanted(), Err("Choose at least one folder"));
        draft.edit(Edit::Take("series".into()));
        assert!(draft.wrong.is_some());
        draft.edit(Edit::Take("/mnt/a/series/".into()));
        assert_eq!(draft.folders, ["/mnt/a/series"]);
        draft.edit(Edit::Take("/mnt/a/series/old".into()));
        let wrong = draft.wrong.as_deref();
        assert_eq!(wrong, Some("/mnt/a/series is chosen already"));
        // A name that begins the same is another folder.
        draft.edit(Edit::Take("/mnt/a/series2".into()));
        assert_eq!(draft.folders.len(), 2);
        draft.edit(Edit::Take("/mnt/a".into()));
        assert_eq!(draft.folders, ["/mnt/a"], "the others are in it");
        draft.edit(Edit::Every("0".into()));
        assert!(draft.wanted().is_err());
        draft.edit(Edit::Regular(false));
        assert_eq!(draft.wanted().unwrap().every_minutes, 60);
        draft.edit(Edit::Path("/mnt/b".into()));
        assert!(draft.wanted().is_err(), "it would be forgotten");
    }
}
