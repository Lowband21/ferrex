//! Files whose match is missing or doubtful, and what to do about them.

pub mod albums;
pub mod local;
pub mod markers;
pub mod music;
/// Preview, confirm and undo shared watch status.
pub mod progress;
pub(crate) mod unclear;

use crate::{
    ask::{Ask, Method, Request, Trouble},
    clock::{count, many},
    origins::{Comparison, Offer},
    sources::offered::length,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

/// What there is to look at. The answer is a [`Review`]. `?group=` names the
/// group that is wanted, `?library=` a library, and `?after=` where to go on.
pub const REVIEW: &str = "/api/v1/admin/review";
/// Everything about one of them, as a [`Case`].
pub const CASE: &str = "/api/v1/admin/review/{id}";
/// POST the observed revision to compare this release with local Shoko.
/// The updated case contains evidence only. No decision is recorded.
pub const SHOKO: &str = "/api/v1/admin/review/{id}/shoko";
/// Titles that fit some words, a year, or a link or number of TMDB, IMDb or
/// TVDB, as a list of [`Candidate`]s. `?for=` has the words.
pub const SEARCH: &str = "/api/v1/admin/review/{id}/search";
/// What it would change to choose a title, as an [`Effect`]. `?tmdb=` names
/// the title.
pub const EFFECT: &str = "/api/v1/admin/review/{id}/effect";
/// Carries out a [`Decision`]. The answer is [`Decided`].
pub const DECIDE: &str = "/api/v1/admin/review/decide";
/// GET: the picture of a title that is not in the library. Other answers name
/// its address.
pub const ART: &str = "/api/v1/admin/review/art/{size}/{name}";

/// What there is to look at.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    /// Mixed-library files use the same review desk, with a different
    /// decision and revision contract from ordinary match suggestions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub releases: Vec<ReleaseCount>,
    /// How many there are in each group, also where there are none.
    pub groups: Vec<Counted>,
    /// In how many libraries they are.
    pub libraries: u64,
    /// Those of the group that was asked for, the latest first.
    pub items: Vec<Item>,
    /// Asks for those after these.
    pub next: Option<String>,
}

/// Files that need a decision or a repair in one visible library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseCount {
    /// Scope for all three counters.
    pub library: Uuid,
    /// Library label displayed in Review.
    pub name: String,
    /// Local assignments that can be approved in Review.
    pub pending: u64,
    /// Files that need attention before matching can proceed.
    pub repairs: u64,
    /// Possible transfers from missing recordings, including decisions
    /// waiting for verification on the next scan.
    #[serde(default)]
    pub moves: u64,
    /// Albums awaiting a release choice.
    #[serde(default)]
    pub music: u64,
    /// Chosen and skipped albums available for undo.
    #[serde(default)]
    pub music_decided: u64,
}

impl ReleaseCount {
    /// Decisions are still available for comparison and undo.
    pub fn has_albums(&self) -> bool {
        self.music != 0 || self.music_decided != 0
    }

    /// Summarize outstanding work, including a link to past album decisions.
    pub fn label(&self) -> String {
        let mut counts = Vec::new();
        if self.music != 0 {
            counts.push(many(self.music, "album to match", "albums to match"));
        } else if self.music_decided != 0 {
            counts.push(many(
                self.music_decided,
                "album decision",
                "album decisions",
            ));
        }
        if self.moves != 0 {
            counts.push(many(
                self.moves,
                "possible recording move",
                "possible recording moves",
            ));
        }
        if self.pending != 0 {
            counts.push(format!("{} awaiting review", self.pending));
        }
        if self.repairs != 0 {
            counts.push(format!("{} for repair", self.repairs));
        }
        format!("{} · {}", self.name, counts.join(" · "))
    }
}

/// How many there are in a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counted {
    /// The group.
    pub group: Group,
    /// How many are in it.
    pub count: u64,
}

/// Why something is here.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    /// Nothing fits, or several titles fit equally well.
    #[default]
    Unmatched,
    /// Something was chosen, but not everything speaks for it.
    Doubtful,
    /// The file or folder cannot be read or used.
    Unreadable,
    /// The title is right, but its details or artwork are missing.
    Details,
    /// Somebody decided about it.
    Decided,
    /// Something a newer server knows.
    #[serde(other)]
    Unknown,
}

/// A film, a series or a file that somebody should look at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// Its name in addresses, which stays the same.
    pub id: String,
    /// Why it is here.
    pub group: Group,
    /// The title that the file says, or else the name of the file.
    pub name: String,
    /// The same in a few words, such as `Two films have this title`.
    pub why: String,
    /// The library it is in.
    pub library: Uuid,
    /// Where artwork for it is, below the server's address.
    pub poster: Option<String>,
    /// The title that fits best, if one fits well enough to take it without
    /// a closer look, such as `The Fall (2006)`.
    pub best: Option<String>,
    /// Whether it is so short that it can be a trailer.
    #[serde(default)]
    pub is_short: bool,
    /// Only new local proposals have a version for batch approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_version: Option<i64>,
    /// The series of an unpublished episode. Titles alone are ambiguous.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_episode_of: Option<Uuid>,
}

/// The accepted source stays identifiable across metadata changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalTitle {
    /// Stable identity of the approved film or series.
    pub item: Uuid,
    /// Revision required for a new assignment or watch preview.
    pub stamp: i64,
    /// Attached catalog title, independent of watched status.
    pub tmdb: Option<u64>,
}

/// Everything about one of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Case {
    /// What it is.
    pub item: Item,
    /// What speaks for one of the titles, as in `The length points to 2006`.
    pub hint: Option<String>,
    /// What happened, in one or two sentences.
    pub story: String,
    /// Comparing this file with Shoko requires an explicit request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shoko: Option<i64>,
    /// Metadata and watch equivalence are independent decisions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_title: Option<LocalTitle>,
    /// What the file says about itself.
    pub file: File,
    /// Titles that it could be, the best one first.
    pub candidates: Vec<Candidate>,
    /// The number of the title that it has at the moment.
    pub now: Option<u64>,
    /// What can be done about it, without choosing a title.
    pub can: Vec<Verdict>,
}

/// What a file, or the folder of a series, says about itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    /// The name of the file or folder.
    pub name: String,
    /// The library and the folders it is in, as in `Films / The Fall`.
    pub place: String,
    /// Where it is on the server.
    pub path: String,
    /// What a series has, as in `3 seasons with 41 episodes`.
    pub holds: Option<String>,
    /// The title in its name.
    pub title: Option<String>,
    /// The year in its name.
    pub year: Option<i32>,
    /// How long it is, in minutes.
    pub minutes: Option<u32>,
    /// What is spoken in it, such as `English`.
    pub spoken: Vec<String>,
    /// What notes beside it say, as in `TMDB 14784 in the NFO file`.
    pub notes: Vec<String>,
}

/// A title that it could be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    /// Its number at TMDB.
    pub tmdb: u64,
    /// Its title.
    pub title: String,
    /// When it came out.
    pub year: Option<i32>,
    /// What else tells it from others, such as `Short film`.
    pub note: Option<String>,
    /// Who made it.
    pub by: Option<String>,
    /// How long it is, in minutes.
    pub minutes: Option<u32>,
    /// What is spoken in it.
    pub spoken: Vec<String>,
    /// Where its poster is, below the server's address.
    pub poster: Option<String>,
    /// Where a wide picture of it is.
    pub backdrop: Option<String>,
    /// How it compares with the file. What is missing cannot be compared.
    pub fits: Vec<Compared>,
    /// What happens in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story: Option<String>,
    /// What the library has of it, for a title that a source offers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub here: Option<crate::origins::Here>,
}

/// How a title compares with a file in one respect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compared {
    /// In which.
    pub evidence: Evidence,
    /// How well.
    pub fits: Fits,
}

/// What titles and files have in common.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    /// The title.
    Title,
    /// The year.
    Year,
    /// How long it is.
    Length,
    /// What is spoken.
    Spoken,
    /// What notes beside the file say.
    Notes,
    /// Something a newer server knows.
    #[serde(other)]
    Unknown,
}

/// How well something fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fits {
    /// It is the same.
    Same,
    /// It is almost the same.
    Close,
    /// It is something else.
    Different,
    /// Nobody can say.
    #[serde(other)]
    Unknown,
}

/// What somebody decides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Verdict {
    /// It is this title.
    Choose {
        /// Its number at TMDB.
        tmdb: u64,
    },
    /// Add facts to a published local match without replacing the title.
    Attach {
        tmdb: u64,
        item: Uuid,
        stamp: i64,
    },
    Detach {
        item: Uuid,
        stamp: i64,
    },
    /// Each of them is the title that fits it best.
    ChooseBest,
    /// Publish a single local proposal, in the version the reviewer saw.
    PublishLocal {
        versions: std::collections::BTreeMap<String, i64>,
    },
    /// The title that it has is right.
    Confirm,
    /// Nobody needs to hear of it again.
    Ignore,
    /// It is no film, but the trailer of one.
    Trailer,
    /// What was decided about it no longer counts.
    Undo,
    /// It was moved, renamed or repaired, so it is worth another look.
    LookAgain,
    /// Something a newer server knows.
    #[serde(other)]
    Unknown,
}

/// What somebody decided about one or more of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    /// Which.
    pub ids: Vec<String>,
    /// What.
    pub verdict: Verdict,
}

/// What came of a decision.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decided {
    /// Those it was carried out for.
    pub done: Vec<String>,
    /// Those it was not carried out for, and why.
    pub refused: Vec<Refused>,
}

/// Something that a decision was not carried out for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refused {
    /// Which.
    pub id: String,
    /// Why, in a sentence without a full stop.
    pub why: String,
}

/// What it would change to choose a title.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Effect {
    /// How many files get another title.
    pub files: u64,
    /// The title that they have now, as in `The Fall (2019)`.
    pub replaces: Option<String>,
    /// A title in the library that they join, because it is the same.
    pub joins: Option<String>,
    /// How many people have watched some of it.
    pub people: u64,
    /// How to name the folder so that it is found without help next time.
    pub folder: Option<String>,
    /// What people call the program that names the folders here.
    pub program: Option<String>,
}

impl Group {
    /// Those to choose from, in the order they are listed.
    pub const ALL: [Self; 5] = [
        Self::Unmatched,
        Self::Doubtful,
        Self::Unreadable,
        Self::Details,
        Self::Decided,
    ];

    /// What to call it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Unmatched => "Not matched",
            Self::Doubtful => "Could be wrong",
            Self::Unreadable => "Cannot be read",
            Self::Details => "Details missing",
            Self::Decided => "Decided",
            Self::Unknown => "Other",
        }
    }

    /// Its name in addresses.
    pub fn name(self) -> &'static str {
        match self {
            Self::Unmatched => "unmatched",
            Self::Doubtful => "doubtful",
            Self::Unreadable => "unreadable",
            Self::Details => "details",
            Self::Decided => "decided",
            Self::Unknown => "unknown",
        }
    }

    /// What to say when nothing is in it.
    pub fn nothing(self) -> (&'static str, &'static str) {
        match self {
            Self::Unmatched => (
                "Every file has its title",
                "Files that Ferrex cannot find a title for appear here.",
            ),
            Self::Doubtful => (
                "Every title fits",
                "Titles that Ferrex is not sure about appear here.",
            ),
            Self::Unreadable => (
                "Every file can be read",
                "Files that are damaged or locked away appear here.",
            ),
            Self::Details => (
                "Nothing is missing",
                "Titles without details or artwork appear here.",
            ),
            Self::Decided | Self::Unknown => (
                "Nobody has decided anything yet",
                "What you decide about files appears here, and can be taken \
                 back.",
            ),
        }
    }
}

impl Review {
    /// How many wait for somebody.
    pub fn open(&self) -> u64 {
        let open = self.groups.iter();
        let open = open.filter(|one| one.group != Group::Decided);
        open.map(|one| one.count)
            .chain(
                self.releases
                    .iter()
                    .flat_map(|r| [r.pending, r.repairs, r.moves, r.music]),
            )
            .sum()
    }

    /// `19 files in 4 libraries`.
    pub fn summary(&self) -> String {
        match self.open() {
            0 => "Nothing waits for you".into(),
            open if self.releases.iter().any(|r| r.music != 0) => {
                format!("{} to review", many(open, "item", "items"))
            }
            open if !self.releases.is_empty() => {
                format!("{} to review", many(open, "file", "files"))
            }
            open => format!(
                "{} in {}",
                many(open, "file", "files"),
                many(self.libraries, "library", "libraries"),
            ),
        }
    }
}

/// What to say if no title fits a search, and what to try.
pub const NOTHING: (&str, &str) = (
    "Nothing has that title",
    "Fewer words find more. A link or number from TMDB, IMDb or TVDB always \
     works.",
);

impl Candidate {
    /// `The Fall (2006)`.
    pub fn name(&self) -> String {
        match self.year {
            Some(year) => format!("{} ({year})", self.title),
            None => self.title.clone(),
        }
    }

    /// `2006 · 1:57 · TMDB 14784`.
    pub fn about(&self) -> String {
        self.line(Some(format!("TMDB {}", self.tmdb)))
    }

    /// `2006 · 1:57`, as far as anybody knows, and something more.
    fn line(&self, last: Option<String>) -> String {
        let year = self.year.map(|year| year.to_string());
        let parts = [year, self.minutes.map(length), last];
        let parts: Vec<_> = parts.into_iter().flatten().collect();
        parts.join(" \u{b7} ")
    }

    /// `Tarsem Singh · 1:57`, as far as anybody knows.
    pub fn made(&self) -> String {
        let parts = [self.by.clone(), self.minutes.map(length)];
        let parts: Vec<_> = parts.into_iter().flatten().collect();
        parts.join(" \u{b7} ")
    }

    /// `2019, short film`.
    pub fn when(&self) -> String {
        let year = self.year.map(|year| year.to_string());
        let note = self.note.as_deref().map(|note| match &year {
            // It goes on after a comma.
            Some(_) => note.to_lowercase(),
            None => note.to_owned(),
        });
        let parts = [year, note].into_iter().flatten();
        parts.collect::<Vec<_>>().join(", ")
    }

    fn fits(&self, evidence: Evidence) -> Fits {
        let mut all = self.fits.iter();
        all.find(|one| one.evidence == evidence)
            .map_or(Fits::Unknown, |one| one.fits)
    }
}

/// A line in which the file and the titles are compared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// What is compared.
    pub name: String,
    /// What the file says, and whether it says anything.
    pub file: (String, bool),
    /// What each title says, and how well that fits, if it is about that.
    pub titles: Vec<(String, Option<Fits>)>,
    /// Whether these are texts to read, and not words.
    pub is_long: bool,
}

/// Something to say about the one that somebody looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// The heading above it.
    pub name: &'static str,
    /// What there is to say.
    pub words: String,
    /// A name to take over as it is.
    pub code: Option<String>,
}

impl Case {
    /// Everything that can be compared, line by line, with some titles.
    pub fn lines<'a>(
        &self,
        titles: impl Iterator<Item = &'a Candidate> + Clone,
    ) -> Vec<Line> {
        let line = |name: &str,
                    evidence,
                    said: Option<String>,
                    none: &str,
                    says: fn(&Candidate, Fits) -> String| {
            let known = said.is_some();
            let titles = titles.clone().map(|one| {
                let fits = one.fits(evidence);
                (says(one, fits), Some(fits))
            });
            Line {
                name: String::from(name),
                file: (said.unwrap_or_else(|| none.to_owned()), known),
                titles: titles.collect(),
                is_long: false,
            }
        };
        let list = |all: &[String]| (!all.is_empty()).then(|| all.join(", "));
        let file = &self.file;
        vec![
            line(
                "Title",
                Evidence::Title,
                file.title.clone(),
                "Not in the name",
                |one, fits| match fits {
                    Fits::Same => "Same".into(),
                    Fits::Unknown => "Cannot compare".into(),
                    Fits::Close | Fits::Different => one.title.clone(),
                },
            ),
            line(
                "Year",
                Evidence::Year,
                file.year.map(|year| year.to_string()),
                "Not in the name",
                |one, fits| match (one.year, fits) {
                    (None, _) => "Not known".into(),
                    (_, Fits::Unknown) => "Cannot compare".into(),
                    (Some(year), _) => year.to_string(),
                },
            ),
            line(
                "Length",
                Evidence::Length,
                file.minutes.map(length),
                "Not known",
                |one, _| one.minutes.map_or("Not known".into(), length),
            ),
            line(
                "Spoken",
                Evidence::Spoken,
                list(&file.spoken),
                "Not known",
                |one, _| match one.spoken.as_slice() {
                    [] => "None listed".into(),
                    some => some.join(", "),
                },
            ),
            line(
                "Notes",
                Evidence::Notes,
                list(&file.notes),
                "None found",
                |_, fits| match fits {
                    Fits::Same | Fits::Close => "Name this title".into(),
                    Fits::Different => "Name another title".into(),
                    Fits::Unknown => "Would settle it".into(),
                },
            ),
        ]
    }

    /// What it means to keep the file as a trailer: a heading and a sentence.
    pub fn as_trailer(&self) -> Option<(&'static str, &'static str)> {
        self.can.contains(&Verdict::Trailer).then_some((
            "If you keep it as a trailer",
            "It is no film any more, and plays from the page of its film \
             instead.",
        ))
    }
}

impl Effect {
    /// What changes, in a few sentences.
    pub fn say(&self) -> String {
        let one = self.files == 1;
        let files = many(self.files, "file", "files");
        let first = match (&self.replaces, &self.joins) {
            (_, Some(other)) => {
                let join = if one { "joins" } else { "join" };
                format!("{files} {join} {other}, which is in the library.")
            }
            (Some(old), None) => {
                let (is, get) = if one {
                    ("is", "It gets")
                } else {
                    ("are", "They get")
                };
                format!(
                    "{files} {is} no longer {old}. {get} the right title, \
                     artwork and details."
                )
            }
            (None, None) => {
                let (get, own) = if one {
                    ("gets", "its")
                } else {
                    ("get", "their")
                };
                format!("{files} {get} {own} title, artwork and details.")
            }
        };
        let history = match self.people {
            0 => "Nobody has watched it yet, so no history moves.".into(),
            1 => "What one person watched moves along.".into(),
            some => format!("What {} people watched moves along.", count(some)),
        };
        format!("{first} {history}")
    }

    /// How to name the folder: a sentence, and the name to copy.
    pub fn advice(&self) -> Option<(String, &str)> {
        let folder = self.folder.as_deref()?;
        let words = match &self.program {
            Some(program) => format!("Name the folder like this in {program}:"),
            None => "Name the folder like this:".into(),
        };
        Some((words, folder))
    }
}

impl Verdict {
    /// What else can be done about one is said beside its details, since it
    /// does not end anything.
    pub fn is_aside(&self) -> bool {
        matches!(self, Self::LookAgain)
    }

    /// The word on its button.
    pub fn word(&self) -> Option<&'static str> {
        Some(match self {
            Self::Choose { .. } | Self::Attach { .. } | Self::Unknown => {
                return None;
            }
            Self::Detach { .. } => "Remove TMDB metadata",
            Self::ChooseBest => "Use the best fits",
            Self::Confirm => "It is right",
            Self::PublishLocal { versions } if versions.len() > 1 => {
                "Publish selected local titles"
            }
            Self::PublishLocal { .. } => "Publish local title",
            Self::Ignore => "Ignore",
            Self::Trailer => "Keep as trailer",
            Self::Undo => "Take back",
            Self::LookAgain => "Look again",
        })
    }

    /// What to say once it is done, for all of them, which are one and so
    /// many more.
    fn said(&self, all: &str, more: usize) -> String {
        match self {
            Self::Choose { .. } | Self::ChooseBest => {
                format!("{all}: corrected")
            }
            Self::Attach { .. } => format!(
                "Attached metadata to {all}. Watch histories are separate."
            ),
            Self::Detach { .. } => {
                format!("Removed attached metadata from {all}")
            }
            Self::Confirm => format!("{all}: confirmed"),
            Self::PublishLocal { .. } => {
                format!("Approved {all} for the next scan")
            }
            Self::Ignore => format!("{all}: ignored"),
            Self::Trailer if more == 0 => format!("{all}: kept as a trailer"),
            Self::Trailer => format!("{all}: kept as trailers"),
            Self::Undo => format!("{all}: taken back"),
            Self::LookAgain | Self::Unknown => format!("{all}: looking again"),
        }
    }
}

/// The page as somebody looks at it.
#[derive(Debug, Default)]
pub struct ReviewDesk {
    /// Local matches selected from this same library picker.
    pub local: local::Editor,
    /// Local and MusicBrainz release evidence for a Music library.
    pub albums: albums::Editor,
    /// A single progress preview for the current selection.
    pub progress: progress::Dialog,
    /// Playback timing for a single regular film or series library.
    pub markers: markers::Editor,
    group: Group,
    /// Whether somebody chose the group.
    is_chosen: bool,
    library: Option<Uuid>,
    known: Option<Review>,
    /// Those that are picked. One is looked at, several are decided about
    /// together.
    picked: Vec<String>,
    case: Option<Case>,
    chosen: Option<u64>,
    effect: Option<(u64, Effect)>,
    find: String,
    found: Option<Vec<Candidate>>,
    waits: Waits,
    trouble: Option<String>,
    /// Titles of sources in place of files, while somebody looks at those.
    unclear: Option<unclear::Shelf>,
    /// What the libraries are called.
    homes: Vec<(Uuid, String)>,
    /// Tell late answers from those that still matter: about the list, and
    /// about the one that is picked.
    lists: u64,
    cases: u64,
}

/// What is on its way.
#[derive(Debug, Default)]
struct Waits {
    list: bool,
    case: bool,
    /// The words that titles are searched for with.
    search: Option<String>,
    decision: Option<Sent>,
}

/// A decision that is being carried out.
#[derive(Debug)]
struct Sent {
    decision: Decision,
    /// What those are called that it is about.
    names: BTreeMap<String, String>,
    /// Whether titles of sources come in with it, or stay out.
    is_of_sources: bool,
    /// How many answers are still to come, and how the others ended.
    open: usize,
    ended: Decided,
}

/// What a question of this page is about.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum About {
    /// Accounts and progress affected by one optional watch merge.
    Progress,
    /// A manually requested server connectivity check.
    MusicReference,
    /// A page or an individual MusicBrainz decision.
    Albums,
    /// An operator preview, commit or list of local metadata.
    Local,
    /// Marker coverage, maintenance or a page of files.
    MarkerLibrary,
    /// A lightweight poll while the marker page is visible.
    MarkerStatus,
    /// Occasional coverage refresh, separate from a user's navigation.
    MarkerCoverage,
    /// One cut and its preview or saved revision.
    MarkerFile,
    /// One explicitly selected edge with streaming permission.
    MarkerEdge,
    /// The list, or more of it.
    List {
        /// Whether it goes on where the known part ends.
        more: bool,
    },
    /// Everything about one of them.
    Case,
    /// How many there are in each group, while titles of sources are listed.
    Counts,
    /// The titles of sources that nobody can be sure about, or more of them.
    Unclear {
        /// Whether they go on where the known part ends.
        more: bool,
    },
    /// Everything about one of those.
    Compare,
    /// What somebody has decided about these.
    Chosen(Vec<String>),
    /// Titles that fit these words.
    Search(String),
    /// What choosing a title would change.
    Effect(u64),
    /// A decision that is being carried out.
    Decision,
}

impl ReviewDesk {
    /// What there is to look at, once the server has said it.
    pub fn known(&self) -> Option<&Review> {
        self.known.as_ref()
    }

    /// Distinguish an empty match queue from outstanding local work.
    pub fn empty_message(&self) -> (&'static str, &'static str) {
        if self.is_of_sources() {
            unclear::NOTHING
        } else if self.known.as_ref().is_some_and(|r| !r.releases.is_empty()) {
            (
                "Files to review",
                "Choose a library to inspect the recordings or video releases waiting for review.",
            )
        } else {
            self.group.nothing()
        }
    }

    /// The group that is open.
    pub fn group(&self) -> Group {
        self.group
    }

    /// The library that is looked at, unless it is all of them.
    pub fn library(&self) -> Option<Uuid> {
        self.library
    }

    /// Whether one of the list is picked.
    pub fn is_picked(&self, id: &str) -> bool {
        self.picked.iter().any(|one| one == id)
    }

    /// All that are picked, in the order of the list.
    pub fn picked(&self) -> impl Iterator<Item = &Item> {
        let items = self.known.iter().flat_map(|known| &known.items);
        items.filter(|item| self.is_picked(&item.id))
    }

    /// Everything about the one that is picked.
    pub fn case(&self) -> Option<&Case> {
        let [only] = self.picked.as_slice() else {
            return None;
        };
        self.case.as_ref().filter(|case| case.item.id == *only)
    }

    /// What can be done about everything that is picked, besides choosing a
    /// title for one.
    pub fn can(&self) -> Vec<Verdict> {
        if let Some(case) = self.case() {
            return case.can.clone();
        }
        if self.picked.len() < 2 {
            return Vec::new();
        }
        if self.is_of_sources() {
            return self.can_offers();
        }
        match self.group {
            Group::Unmatched | Group::Doubtful => {
                let best = self.picked().all(|item| item.best.is_some());
                let right = self.group == Group::Doubtful;
                let short = self.picked().all(|item| item.is_short);
                let local = self
                    .picked()
                    .map(|item| Some((item.id.clone(), item.local_version?)))
                    .collect::<Option<std::collections::BTreeMap<_, _>>>()
                    .filter(|versions| {
                        self.group == Group::Unmatched
                            && versions.len() == self.picked.len()
                    })
                    .map(|versions| Verdict::PublishLocal { versions });
                [
                    Some(Verdict::LookAgain),
                    Some(Verdict::Ignore),
                    right.then_some(Verdict::Confirm),
                    best.then_some(Verdict::ChooseBest),
                    short.then_some(Verdict::Trailer),
                    local,
                ]
                .into_iter()
                .flatten()
                .collect()
            }
            Group::Decided => vec![Verdict::Undo],
            Group::Unreadable | Group::Details | Group::Unknown => {
                vec![Verdict::Ignore, Verdict::LookAgain]
            }
        }
    }

    /// What the first button does: it takes the chosen title, or says that
    /// the one it has is right. For several, it is what helps the most.
    pub fn lead(&self) -> Option<(String, Verdict)> {
        let mut can = self.can();
        let Some(case) = self.case() else {
            // To ignore them is a way out, and not where this leads.
            let leads = |one: &Verdict| {
                let best =
                    [Verdict::ChooseBest, Verdict::Confirm, Verdict::Trailer];
                best.contains(one)
                    || matches!(
                        one,
                        Verdict::Undo | Verdict::PublishLocal { .. }
                    )
            };
            let most = can.pop().filter(leads)?;
            return Some((self.word(&most)?.to_owned(), most));
        };
        if let Some(title) = self.chosen()
            && case.now != Some(title.tmdb)
        {
            let tmdb = title.tmdb;
            if let Some(local) = &case.local_title {
                if local.tmdb.is_some() {
                    return None;
                }
                return Some((
                    format!("Attach metadata for {}", title.name()),
                    Verdict::Attach {
                        tmdb,
                        item: local.item,
                        stamp: local.stamp,
                    },
                ));
            }
            let words = format!("Use {}", title.name());
            return Some((words, Verdict::Choose { tmdb }));
        }
        // Whatever is so short is hardly the title that it has.
        let is_right = self.is_as_it_is();
        let mut can = can.into_iter().rev();
        let first = can.find(|one| match one {
            Verdict::Trailer | Verdict::PublishLocal { .. } => true,
            Verdict::Confirm => is_right,
            _ => false,
        })?;
        Some((first.word()?.to_owned(), first))
    }

    /// Whether the title that is chosen is the one that it has.
    fn is_as_it_is(&self) -> bool {
        let now = self.case().and_then(|case| case.now);
        self.chosen().is_some_and(|title| Some(title.tmdb) == now)
    }

    /// What the buttons before it do, with the word on each.
    pub fn others(&self) -> Vec<(&'static str, Verdict)> {
        let lead = self.lead().map(|(_, lead)| lead);
        let can = self.can().into_iter();
        let can = can.filter(|one| Some(one) != lead.as_ref());
        let one = self.case().is_some();
        // About a title that was not chosen, nobody can say that it is right.
        let is_right = !one || self.is_as_it_is();
        let can = can.filter(|can| match can {
            Verdict::Confirm => is_right,
            can => !(one && can.is_aside()),
        });
        can.filter_map(|can| Some((self.word(&can)?, can)))
            .collect()
    }

    /// The word on the button for a decision.
    fn word(&self, verdict: &Verdict) -> Option<&'static str> {
        match self.is_of_sources() {
            true => unclear::word(verdict, self.picked.len() > 1),
            false => verdict.word(),
        }
    }

    /// What to know before deciding.
    pub fn note(&self) -> &'static str {
        match (self.is_of_sources(), self.group) {
            (true, _) if self.picked.len() > 1 || self.corrects() => {
                "In the catalogue you can change that again."
            }
            (true, _) => "The rules take it as soon as you choose.",
            (_, Group::Decided) => "What you take back comes up again.",
            _ => "Scans keep your choice.",
        }
    }

    /// Everything that can be compared, line by line, with some titles.
    pub fn lines<'a>(
        &self,
        titles: impl Iterator<Item = &'a Candidate> + Clone,
    ) -> Vec<Line> {
        self.offered_lines(titles.clone())
            .or_else(|| Some(self.case()?.lines(titles)))
            .unwrap_or_default()
    }

    /// Whose side of the comparison the first column is: `Your file`, or `At
    /// North TV`.
    pub fn side(&self) -> String {
        let holds = self.case().and_then(|case| case.file.holds.as_ref());
        match (self.offered(), holds) {
            (Some(found), _) => format!("At {}", found.from),
            (None, Some(_)) => "Your folder".into(),
            (None, None) => "Your file".into(),
        }
    }

    /// The chosen title in a line: `2006 · 1:57 · TMDB 14784`. Beside a title
    /// of a source, the table has its number, and this says who made it.
    pub fn about(&self, title: &Candidate) -> String {
        match self.is_of_sources() {
            true => title.line(title.by.clone()),
            false => title.about(),
        }
    }

    /// What there is to say about the one that somebody looks at, and about
    /// the title that they have chosen for it.
    pub fn says(&self) -> Vec<Part> {
        let Some(case) = self.case() else {
            return Vec::new();
        };
        let part = |name, words: String| Part {
            name,
            words,
            code: None,
        };
        let trailer = case.as_trailer();
        let effect = self.effect();
        let changes = effect.map(Effect::say);
        let changes = changes.or_else(|| self.offered_changes());
        let advice = effect.and_then(Effect::advice);
        let all = [
            Some(part("Why it is here", case.story.clone())),
            trailer.map(|(name, words)| part(name, words.into())),
            changes.map(|words| part("What this choice changes", words)),
            advice.map(|(words, folder)| Part {
                code: Some(folder.to_owned()),
                ..part("So it matches by itself next time", words)
            }),
        ];
        all.into_iter().flatten().collect()
    }

    /// As many titles as there is room for side by side, with the chosen one
    /// among them, and then all others.
    pub fn beside(&self, room: usize) -> (Vec<&Candidate>, Vec<&Candidate>) {
        let all = self.titles();
        let room = room.clamp(1, all.len().max(1));
        let chosen = all.iter().position(|one| Some(one.tmdb) == self.chosen);
        let last = chosen.filter(|at| *at >= room).unwrap_or(room - 1);
        let (beside, others): (Vec<_>, Vec<_>) = all
            .iter()
            .enumerate()
            .partition(|(at, _)| *at < room - 1 || *at == last);
        let beside = beside.into_iter().map(|(_, title)| title);
        let others = others.into_iter().map(|(_, title)| title);
        (beside.collect(), others.collect())
    }

    /// Where the artwork is that the page shows.
    pub(crate) fn pictures(&self) -> impl Iterator<Item = &String> {
        let items = self.known.iter().flat_map(|known| &known.items);
        let titles = self.titles().iter();
        let titles = titles.flat_map(|one| [&one.poster, &one.backdrop]);
        items.map(|item| &item.poster).chain(titles).flatten()
    }

    /// The titles to compare: what somebody searched for, or else what the
    /// server found.
    pub fn titles(&self) -> &[Candidate] {
        match (&self.found, self.case()) {
            (Some(found), Some(_)) => found,
            (None, Some(case)) => &case.candidates,
            (_, None) => &[],
        }
    }

    /// Whether the titles are those that somebody searched for.
    pub fn is_searched(&self) -> bool {
        self.found.is_some()
    }

    /// The title that is chosen.
    pub fn chosen(&self) -> Option<&Candidate> {
        let mut titles = self.titles().iter();
        titles.find(|title| Some(title.tmdb) == self.chosen)
    }

    /// What the chosen title would change, once that is known.
    pub fn effect(&self) -> Option<&Effect> {
        let (of, effect) = self.effect.as_ref()?;
        (Some(*of) == self.chosen).then_some(effect)
    }

    /// What is typed into the search for another title.
    pub fn find(&self) -> &str {
        &self.find
    }

    /// Whether the list is on its way.
    pub fn is_waiting(&self) -> bool {
        self.waits.list
    }

    /// Whether the list or the one that is picked is on its way.
    pub fn is_asking(&self) -> bool {
        self.waits.list || self.waits.case
    }

    /// Libraries with releases that wait, listed above the files.
    pub fn releases(&self) -> &[ReleaseCount] {
        let known = self.known.as_ref().filter(|_| !self.is_of_sources());
        known.map_or(&[], |known| &known.releases)
    }

    /// Whether the list of files is open and none of them waits, although
    /// nobody has chosen to see that.
    pub(crate) fn has_nothing(&self) -> bool {
        let known = self.known.as_ref();
        let has_nothing = known.is_some_and(|known| known.open() == 0);
        let is_elsewhere = self.is_of_sources() || self.has_editor();
        has_nothing
            && !is_elsewhere
            && !self.is_chosen
            && self.library.is_none()
    }

    /// Whether something else lies in place of the list.
    fn has_editor(&self) -> bool {
        self.local.visible()
            || self.albums.library().is_some()
            || self.markers.library().is_some()
    }

    /// Whether titles are being searched for.
    pub fn is_searching(&self) -> bool {
        self.waits.search.is_some()
    }

    /// Whether a decision is being carried out.
    pub fn is_deciding(&self) -> bool {
        self.waits.decision.is_some()
    }

    /// Why the last question has no answer.
    pub fn trouble(&self) -> Option<&str> {
        self.trouble.as_deref()
    }

    /// Open the appropriate review editor for the selected library.
    pub fn select_library(
        &mut self,
        library: Option<Uuid>,
        kind: Option<crate::libraries::Kind>,
    ) -> Vec<Request> {
        self.close_editors();
        let releases = library.and_then(|id| {
            self.known
                .as_ref()?
                .releases
                .iter()
                .find(|r| r.library == id)
        });
        let focus = releases.map(|r| r.pending > 0);
        let moving = releases.is_some_and(|r| r.moves > 0);
        let kind = kind.or_else(|| {
            focus.map(|_| {
                if moving || releases.is_some_and(ReleaseCount::has_albums) {
                    crate::libraries::Kind::Music
                } else {
                    crate::libraries::Kind::Anime
                }
            })
        });
        if let (
            Some(id),
            Some(
                kind @ (crate::libraries::Kind::Music
                | crate::libraries::Kind::Anime),
            ),
        ) = (library, kind)
        {
            self.library = Some(id);
            self.pick_nothing();
            self.lists += 1;
            self.waits.list = false;
            if kind == crate::libraries::Kind::Music && moving {
                self.local.moving = true;
            }
            if kind == crate::libraries::Kind::Anime
                && let Some(awaiting) = focus
            {
                self.local.awaiting = awaiting;
                self.local.repairing = !awaiting;
            }
            return self.local.open(id, kind);
        }
        self.open_library(library)
    }

    /// Closes whatever lies in place of the list of files.
    fn close_editors(&mut self) {
        self.progress.close();
        self.local.close();
        self.albums.close();
        self.markers.close();
        self.unclear = None;
    }

    pub(crate) fn open_albums(
        &mut self,
        id: Uuid,
        decided: bool,
    ) -> Vec<Request> {
        self.progress.close();
        self.local.close();
        self.markers.close();
        self.unclear = None;
        self.library = Some(id);
        self.pick_nothing();
        self.lists += 1;
        self.waits.list = false;
        self.albums.open(id, decided)
    }

    pub(crate) fn album_answer(
        &mut self,
        serial: u64,
        reply: Result<music::Page, Trouble>,
    ) {
        let Some((library, undo)) = self.albums.hear(serial, reply) else {
            return;
        };
        if let Some(counts) = self
            .known
            .as_mut()
            .and_then(|k| k.releases.iter_mut().find(|r| r.library == library))
        {
            let (from, to) = if undo {
                (&mut counts.music_decided, &mut counts.music)
            } else {
                (&mut counts.music, &mut counts.music_decided)
            };
            *from = from.saturating_sub(1);
            *to = to.saturating_add(1);
        }
    }

    pub(crate) fn open_markers(
        &mut self,
        id: Uuid,
        series: bool,
    ) -> Vec<Request> {
        // Retire pending title selections without changing Review's library.
        self.progress.close();
        self.local.close();
        self.albums.close();
        self.unclear = None;
        self.pick_nothing();
        self.lists += 1;
        self.waits.list = false;
        self.markers.open(id, series)
    }

    /// Opens a group.
    pub fn open(&mut self, group: Group) -> Vec<Request> {
        self.is_chosen = true;
        self.look_for(group, self.library)
    }

    /// Shows one library alone, or all of them. The group is the first one
    /// with something in it, until somebody chooses another.
    pub fn open_library(&mut self, library: Option<Uuid>) -> Vec<Request> {
        self.is_chosen &= self.library == library;
        self.look_for(self.group, library)
    }

    fn look_for(
        &mut self,
        group: Group,
        library: Option<Uuid>,
    ) -> Vec<Request> {
        (self.group, self.library) = (group, library);
        self.unclear = None;
        self.pick_nothing();
        self.empty_list();
        if let Some(known) = &mut self.known {
            known.releases.clear();
        }
        vec![self.list(None)]
    }

    fn empty_list(&mut self) {
        if let Some(known) = &mut self.known {
            known.items.clear();
            known.next = None;
        }
    }

    /// Goes further back in the list.
    pub fn go_back(&mut self) -> Vec<Request> {
        let next = self.known.as_ref().and_then(|known| known.next.clone());
        match next {
            Some(next) if !self.waits.list => vec![self.list(Some(next))],
            _ => Vec::new(),
        }
    }

    /// Looks at one of them alone.
    pub fn pick(&mut self, id: String) -> Vec<Request> {
        if self.picked == [id.as_str()] {
            return Vec::new();
        }
        self.pick_nothing();
        self.picked.push(id);
        self.look()
    }

    /// Adds one to those that are decided about together, or takes it out.
    pub fn also(&mut self, id: String) -> Vec<Request> {
        let mut picked = std::mem::take(&mut self.picked);
        match picked.iter().position(|one| *one == id) {
            Some(at) => drop(picked.remove(at)),
            None => picked.push(id),
        }
        self.pick_nothing();
        self.picked = picked;
        self.look()
    }

    // Expand only a single release, within its own library and series.
    // No hidden pages, title comparisons or previously chosen files.
    fn related_local(&self) -> Option<(bool, Vec<String>)> {
        if self.group != Group::Unmatched
            || self.picked.len() != 1
            || self.is_waiting()
            || self.is_deciding()
        {
            return None;
        }
        let one = self.picked().next()?;
        one.local_version?;
        let same = self.known()?.items.iter().filter(|row| {
            row.group == Group::Unmatched
                && row.local_version.is_some()
                && row.library == one.library
                && row.local_episode_of == one.local_episode_of
        });
        let ids: Vec<_> = std::iter::once(one.id.clone())
            .chain(
                same.filter(|row| row.id != one.id)
                    .map(|row| row.id.clone()),
            )
            .take(100)
            .collect();
        (ids.len() > 1).then_some((one.local_episode_of.is_some(), ids))
    }

    /// Expanding a selection just opens the ordinary batch comparison.
    pub fn related_label(&self) -> Option<String> {
        let (episodes, ids) = self.related_local()?;
        let what = if episodes {
            "episodes from this series"
        } else {
            "local titles here"
        };
        Some(format!("Select {} {what}", ids.len()))
    }

    /// Never sends an approval, even when all the releases can be published.
    pub fn pick_related(&mut self) -> Vec<Request> {
        if let Some((_, ids)) = self.related_local() {
            self.pick_nothing();
            self.picked = ids;
        }
        vec![]
    }

    fn pick_nothing(&mut self) {
        self.progress.close();
        self.picked.clear();
        self.case = None;
        self.chosen = None;
        self.effect = None;
        self.find.clear();
        self.found = None;
        self.waits.case = false;
        self.waits.search = None;
        self.cases += 1;
    }

    fn look(&mut self) -> Vec<Request> {
        let [only] = self.picked.as_slice() else {
            return Vec::new();
        };
        if self.is_of_sources() {
            let only = only.clone();
            return self.compare(&only, false);
        }
        let path = CASE.replace("{id}", &crate::escape(only));
        self.waits.case = true;
        vec![self.get(About::Case, path)]
    }

    /// Ask only about the current release. A new selection invalidates the reply.
    pub fn compare_shoko(&mut self) -> Vec<Request> {
        if self.waits.case || self.is_deciding() {
            return Vec::new();
        }
        let Some(case) = self.case() else {
            return Vec::new();
        };
        let Some(version) = case.shoko else {
            return Vec::new();
        };
        let path = SHOKO.replace("{id}", &crate::escape(&case.item.id));
        self.waits.case = true;
        self.trouble = None;
        vec![Request {
            method: Method::Post,
            body: Some(version.to_string()),
            ..self.get(About::Case, path)
        }]
    }

    /// Whether a file comparison has yet to return.
    pub fn is_comparing(&self) -> bool {
        self.waits.case && self.case().is_some()
    }

    /// Chooses a title to see what that would change.
    pub fn choose(&mut self, tmdb: u64) -> Vec<Request> {
        if self.chosen == Some(tmdb) {
            return Vec::new();
        }
        self.chosen = Some(tmdb);
        self.ask_effect()
    }

    fn ask_effect(&mut self) -> Vec<Request> {
        // The ordinary retitle preview describes a different operation, and
        // for a title of a source there is nothing more to ask.
        let is_local = self.case().is_some_and(|c| c.local_title.is_some());
        if is_local || self.is_of_sources() {
            return Vec::new();
        }
        let (Some(tmdb), [only]) = (self.chosen, self.picked.as_slice()) else {
            return Vec::new();
        };
        let path = EFFECT.replace("{id}", &crate::escape(only));
        let path = format!("{path}?tmdb={tmdb}");
        vec![self.get(About::Effect(tmdb), path)]
    }

    /// Something was typed into the search for another title. Without words,
    /// the titles are again those that the server found.
    pub fn type_find(&mut self, text: String) -> Vec<Request> {
        self.find = text;
        if !self.find.trim().is_empty() {
            return Vec::new();
        }
        self.waits.search = None;
        if self.found.take().is_none() {
            return Vec::new();
        }
        self.choose_first();
        self.ask_effect()
    }

    /// Searches for it.
    pub fn search(&mut self) -> Vec<Request> {
        let words = self.find.trim().to_owned();
        let [only] = self.picked.as_slice() else {
            return Vec::new();
        };
        if words.is_empty() || self.waits.search.as_ref() == Some(&words) {
            return Vec::new();
        }
        let path = self.offer_search(only, &words).unwrap_or_else(|| {
            let path = SEARCH.replace("{id}", &crate::escape(only));
            format!("{path}?for={}", crate::escape(&words))
        });
        self.waits.search = Some(words.clone());
        vec![self.get(About::Search(words), path)]
    }

    /// Decides about everything that is picked.
    pub fn decide(&mut self, verdict: Verdict) -> Vec<Request> {
        if matches!(&verdict, Verdict::PublishLocal { .. })
            && !self.can().contains(&verdict)
        {
            return Vec::new();
        }
        if matches!(&verdict, Verdict::Attach { .. })
            && !self.lead().is_some_and(|(_, v)| v == verdict)
        {
            return Vec::new();
        }
        if matches!(&verdict, Verdict::Detach { .. })
            && !self.can().contains(&verdict)
        {
            return Vec::new();
        }
        if self.picked.is_empty() || self.is_deciding() {
            return Vec::new();
        }
        if self.is_of_sources() && verdict == Verdict::LookAgain {
            let [only] = self.picked.as_slice() else {
                return Vec::new();
            };
            let only = only.clone();
            return self.compare(&only, true);
        }
        let decision = Decision {
            ids: self.picked.clone(),
            verdict,
        };
        self.trouble = None;
        let requests = match self.is_of_sources() {
            true => self.decide_offers(&decision),
            false => {
                let body = serde_json::to_string(&decision).ok();
                let request = self.get(About::Decision, DECIDE.to_owned());
                vec![Request {
                    method: Method::Post,
                    body,
                    ..request
                }]
            }
        };
        let open = self.case.iter().map(|case| &case.item);
        let names = self.picked().chain(open);
        let names = names.map(|item| (item.id.clone(), item.name.clone()));
        self.waits.decision = (!requests.is_empty()).then(|| Sent {
            names: names.collect(),
            decision,
            is_of_sources: self.is_of_sources() && !self.corrects(),
            open: requests.len(),
            ended: Decided::default(),
        });
        requests
    }

    fn list(&mut self, after: Option<String>) -> Request {
        self.lists += 1;
        self.waits.list = true;
        self.trouble = None;
        let more = after.is_some();
        if let Some(path) = self.offers_path(after.as_deref()) {
            return self.get(About::Unclear { more }, path);
        }
        let library = self.library.map(|id| id.to_string());
        let parts = [("library", library), ("after", after)];
        let mut path = format!("{REVIEW}?group={}", self.group.name());
        for (name, value) in parts {
            if let Some(value) = value {
                path += &format!("&{name}={}", crate::escape(&value));
            }
        }
        self.get(About::List { more }, path)
    }

    fn get(&self, about: About, path: String) -> Request {
        let number = self.number(&about);
        let ask = Ask::Review(number, about);
        Request {
            ask,
            method: Method::Get,
            path,
            body: None,
        }
    }

    fn number(&self, about: &About) -> u64 {
        match about {
            About::List { .. } | About::Unclear { .. } => self.lists,
            About::Case
            | About::Compare
            | About::Search(_)
            | About::Effect(_) => self.cases,
            About::Albums
            | About::Counts
            | About::Chosen(_)
            | About::MusicReference
            | About::Local
            | About::Progress
            | About::Decision
            | About::MarkerStatus
            | About::MarkerCoverage
            | About::MarkerLibrary
            | About::MarkerFile
            | About::MarkerEdge => 0,
        }
    }

    /// Whether an answer still belongs to what somebody looks at.
    fn counts(&self, number: u64, about: &About) -> bool {
        let searched = match about {
            About::Search(words) => self.waits.search.as_ref() == Some(words),
            _ => true,
        };
        searched && number == self.number(about)
    }

    fn choose_first(&mut self) {
        let now = self.case().and_then(|case| case.now);
        let first = self.titles().first().map(|title| title.tmdb);
        let known = self.titles().iter().any(|one| Some(one.tmdb) == now);
        self.chosen = if known { now } else { first };
    }
}

/// An answer to a question of this page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// The list.
    List(Review),
    /// Everything about one.
    Case(Box<Case>),
    /// Titles of sources.
    Offers(Vec<Offer>),
    /// Everything about one of those.
    Compared(Box<Comparison>),
    /// Titles.
    Titles(Vec<Candidate>),
    /// What a title would change.
    Effect(Effect),
    /// How a decision ended.
    Decided(Decided),
}

/// Something to tell about a decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Told {
    /// What happened.
    pub text: String,
    /// Whether it went wrong.
    pub wrong: bool,
}

impl ReviewDesk {
    /// Takes an answer. Returns what to ask because of it, and what to tell.
    pub fn hear(
        &mut self,
        number: u64,
        about: About,
        answer: Result<Heard, Trouble>,
    ) -> (Vec<Request>, Option<Told>) {
        if !self.counts(number, &about) {
            return (Vec::new(), None);
        }
        let heard = match answer {
            Ok(heard) => heard,
            Err(trouble) => return self.failed(&about, trouble),
        };
        let more = matches!(
            about,
            About::List { more: true } | About::Unclear { more: true }
        );
        let heard = match heard {
            Heard::Offers(offers) => Heard::List(self.shelve(offers, more)),
            Heard::Compared(found) => {
                let offer = found.offer.clone();
                match self.lay_out(*found) {
                    Some(case) => Heard::Case(Box::new(case)),
                    None => {
                        self.waits.case = false;
                        let (requests, told) = self.is_clear(&offer);
                        return (requests, Some(told));
                    }
                }
            }
            heard => heard,
        };
        let mut requests = Vec::new();
        match heard {
            Heard::List(review) if about == About::Counts => {
                let known = self.known.get_or_insert_default();
                known.releases = review.releases;
                known.groups = review.groups;
                known.libraries = review.libraries;
            }
            Heard::List(review) => {
                self.waits.list = false;
                self.known = Some(match self.known.take() {
                    Some(mut known) if more => {
                        known.releases = review.releases;
                        known.items.extend(review.items);
                        known.next = review.next;
                        known
                    }
                    Some(known) => begins_anew(known, review),
                    None => review,
                });
                if let Some(other) = self.better_group() {
                    return (self.look_for(other, self.library), None);
                }
                self.keep_in_sight();
                // The first one is open at once, and so is the next one after
                // a decision.
                if self.picked.is_empty() {
                    let known = self.known.iter();
                    let first = known.flat_map(|known| &known.items).next();
                    if let Some(first) = first.map(|item| item.id.clone()) {
                        requests = self.pick(first);
                    }
                }
            }
            Heard::Case(case) => {
                self.waits.case = false;
                self.case = Some(*case);
                self.keep_in_sight();
                self.choose_first();
                requests = self.ask_effect();
            }
            Heard::Titles(titles) => {
                self.waits.search = None;
                self.found = Some(titles);
                self.choose_first();
                requests = self.ask_effect();
            }
            Heard::Effect(effect) => match about {
                About::Effect(of) if Some(of) == self.chosen => {
                    self.effect = Some((of, effect));
                }
                _ => {}
            },
            Heard::Decided(some) => return self.decided(some),
            // They are a list and a case by now.
            Heard::Offers(_) | Heard::Compared(_) => {}
        }
        (requests, None)
    }

    /// Another group, if nothing is in the one that nobody chose.
    fn better_group(&self) -> Option<Group> {
        let known = self.known.as_ref()?;
        let is_chosen = self.is_chosen || self.is_of_sources();
        if is_chosen || !known.items.is_empty() {
            return None;
        }
        let count = |group| {
            let mut groups = known.groups.iter();
            let found = groups.find(|one| one.group == group);
            found.map_or(0, |one| one.count)
        };
        let mut open = Group::ALL.into_iter().filter(|one| {
            *one != Group::Decided && *one != self.group && count(*one) > 0
        });
        // An answer that contradicts itself must not lead in circles.
        open.next().filter(|_| count(self.group) == 0)
    }

    fn failed(
        &mut self,
        about: &About,
        trouble: Trouble,
    ) -> (Vec<Request>, Option<Told>) {
        let mut told = None;
        // Only a server that is older than this console has no such page.
        let is_older = matches!(trouble.status, Some(404 | 405));
        match about {
            About::Unclear { .. } if is_older => {
                self.waits.list = false;
                self.trouble = Some(unclear::OLDER.into());
                return (Vec::new(), None);
            }
            About::List { .. } | About::Unclear { .. } => {
                self.waits.list = false;
            }
            About::Case | About::Compare => self.waits.case = false,
            About::Search(_) => self.waits.search = None,
            About::Decision => self.waits.decision = None,
            // The choice can still be made.
            About::Albums
            | About::MusicReference
            | About::Local
            | About::Progress
            | About::MarkerStatus
            | About::MarkerCoverage
            | About::MarkerLibrary
            | About::MarkerFile
            | About::MarkerEdge
            | About::Counts
            | About::Chosen(_)
            | About::Effect(_) => return (Vec::new(), None),
        }
        if matches!(about, About::Decision | About::Search(_)) {
            let text = format!("{}.", trouble.message);
            told = Some(Told { text, wrong: true });
        } else {
            self.trouble = Some(trouble.message);
        }
        (Vec::new(), told)
    }

    /// Takes in how a decision ended, for all that it is about or for some.
    fn decided(&mut self, some: Decided) -> (Vec<Request>, Option<Told>) {
        let Some(sent) = &mut self.waits.decision else {
            return (Vec::new(), None);
        };
        sent.ended.done.extend(some.done);
        sent.ended.refused.extend(some.refused);
        sent.open = sent.open.saturating_sub(1);
        if sent.open > 0 {
            return (Vec::new(), None);
        }
        let Some(sent) = self.waits.decision.take() else {
            return (Vec::new(), None);
        };
        let (decision, decided) = (sent.decision, sent.ended);
        let name = |id: &String| sent.names.get(id).cloned();
        let told = match (decided.refused.first(), decided.done.first()) {
            (Some(refused), _) => {
                let name = name(&refused.id).unwrap_or_default();
                let more = match decided.refused.len() - 1 {
                    0 => String::new(),
                    more => format!(" The same goes for {more} more."),
                };
                let text = format!("{name}: {}.{more}", refused.why);
                Told { text, wrong: true }
            }
            (None, first) => {
                let name = first.and_then(name).unwrap_or_default();
                let more = decided.done.len().saturating_sub(1);
                let all = several(&name, more);
                let verdict = &decision.verdict;
                let said =
                    sent.is_of_sources.then(|| unclear::said(verdict, &all));
                let said = said.flatten();
                Told {
                    text: said.unwrap_or_else(|| verdict.said(&all, more)),
                    wrong: false,
                }
            }
        };
        // A decision can finish after the operator has switched editors.
        // Returning to titles will fetch the current list for that library.
        if self.has_editor() {
            return (Vec::new(), Some(told));
        }
        let mut requests = self.go_on(&decided.done, &decision.ids);
        // The counts have changed, and more may have come.
        requests.push(self.list(None));
        (requests, Some(told))
    }

    /// Takes those out of the list that are done, and goes on to the next one
    /// if somebody still looks at those that were decided about.
    fn go_on(&mut self, done: &[String], ids: &[String]) -> Vec<Request> {
        let is_done = |id: &String| done.contains(id);
        let items = self.known.iter().flat_map(|known| &known.items);
        let at = items.clone().position(|item| is_done(&item.id));
        if let Some(known) = &mut self.known {
            known.items.retain(|item| !is_done(&item.id));
        }
        let left = self.known.as_ref().map(|known| known.items.as_slice());
        let left = left.unwrap_or_default();
        // The next one takes the place of what is done.
        let next = at.and_then(|at| left.get(at).or(left.last()));
        let next = next.map(|item| item.id.clone());
        let goes_on = self.picked.iter().all(|id| ids.contains(id));
        if !goes_on {
            // Somebody looks at something else by now.
            if self.picked.iter().any(is_done) {
                let mut picked = std::mem::take(&mut self.picked);
                picked.retain(|id| !is_done(id));
                self.pick_nothing();
                self.picked = picked;
                return self.look();
            }
        } else if let Some(next) = next {
            self.pick_nothing();
            return self.pick(next);
        } else if !done.is_empty() {
            self.pick_nothing();
        }
        Vec::new()
    }
}

/// `The Fall and 2 more`.
fn several(name: &str, more: usize) -> String {
    match more {
        0 => name.to_owned(),
        1 => format!("{name} and one more"),
        more => format!("{name} and {more} more"),
    }
}

/// The beginning of the list has come again. What somebody loaded beyond it
/// stays.
fn begins_anew(known: Review, mut news: Review) -> Review {
    // Without more to come, this is all there is.
    if news.next.is_none() {
        return news;
    }
    let mut items = known.items;
    let is_there = |item: &Item| news.items.iter().any(|one| one.id == item.id);
    let Some(last) = items.iter().rposition(is_there) else {
        return news;
    };
    let older = items.split_off(last + 1);
    if !older.is_empty() {
        news.items.extend(older);
        news.next = known.next;
    }
    news
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, name: &str) -> Item {
        Item {
            id: id.into(),
            group: Group::Unmatched,
            name: name.into(),
            why: "Two films have this title".into(),
            library: Uuid::nil(),
            poster: None,
            best: None,
            is_short: false,
            local_version: None,
            local_episode_of: None,
        }
    }

    fn title(tmdb: u64, year: i32, minutes: u32, fits: Fits) -> Candidate {
        Candidate {
            tmdb,
            title: "The Fall".into(),
            year: Some(year),
            note: (minutes < 40).then(|| "Short film".into()),
            by: None,
            minutes: Some(minutes),
            spoken: Vec::new(),
            poster: None,
            backdrop: None,
            story: None,
            here: None,
            fits: vec![
                Compared {
                    evidence: Evidence::Title,
                    fits: Fits::Same,
                },
                Compared {
                    evidence: Evidence::Length,
                    fits,
                },
            ],
        }
    }

    fn case(id: &str) -> Case {
        Case {
            item: item(id, "The Fall"),
            hint: None,
            shoko: None,
            local_title: None,
            story: "Both films fit equally well.".into(),
            file: File {
                title: Some("The Fall".into()),
                minutes: Some(117),
                spoken: vec!["English".into()],
                ..File::default()
            },
            candidates: vec![
                title(14_784, 2006, 117, Fits::Same),
                title(9, 2019, 7, Fits::Different),
            ],
            now: None,
            can: vec![Verdict::Ignore],
        }
    }

    fn review(items: Vec<Item>) -> Review {
        let counted = |(group, count)| Counted { group, count };
        let groups = [(Group::Unmatched, 6), (Group::Decided, 40)];
        Review {
            releases: Vec::new(),
            groups: groups.map(counted).into(),
            libraries: 1,
            items,
            next: None,
        }
    }

    fn number(request: &Request) -> (u64, About) {
        match &request.ask {
            Ask::Review(number, about) => (*number, about.clone()),
            other => panic!("{other:?}"),
        }
    }

    /// Hands an answer to the question it belongs to.
    fn answer(
        desk: &mut ReviewDesk,
        request: &Request,
        heard: Heard,
    ) -> (Vec<Request>, Option<Told>) {
        let (number, about) = number(request);
        desk.hear(number, about, Ok(heard))
    }

    #[test]
    fn catalog_review_compares_the_selected_local_proposal_once() {
        let mut desk = ReviewDesk::default();
        let open = desk.pick("a".into());
        let mut a = case("a");
        a.shoko = Some(47);
        answer(&mut desk, &open[0], Heard::Case(Box::new(a.clone())));
        let check = desk.compare_shoko();
        assert_eq!(check[0].path, SHOKO.replace("{id}", "a"));
        assert_eq!(check[0].body.as_deref(), Some("47"));
        assert!(desk.is_comparing() && desk.compare_shoko().is_empty());
        let other = desk.pick("b".into());
        answer(&mut desk, &other[0], Heard::Case(Box::new(case("b"))));
        answer(&mut desk, &check[0], Heard::Case(Box::new(a)));
        assert_eq!(desk.case().unwrap().item.id, "b");
        assert!(desk.compare_shoko().is_empty());
    }

    #[test]
    fn a_file_and_its_titles_are_compared_line_by_line() {
        let case = case("a");
        let lines = case.lines(case.candidates.iter());
        let told: Vec<_> = lines
            .iter()
            .map(|line| {
                let titles =
                    line.titles.iter().map(|(words, _)| words.as_str());
                let file = line.file.0.as_str();
                (line.name.as_str(), file, titles.collect::<Vec<_>>())
            })
            .collect();
        let expected = [
            ("Title", "The Fall", vec!["Same", "Same"]),
            ("Year", "Not in the name", vec!["Cannot compare"; 2]),
            ("Length", "1:57", vec!["1:57", "0:07"]),
            ("Spoken", "English", vec!["None listed"; 2]),
            ("Notes", "None found", vec!["Would settle it"; 2]),
        ];
        assert_eq!(told, expected);
        assert_eq!(lines[2].titles[1].1, Some(Fits::Different));
        assert_eq!(
            case.candidates[0].about(),
            "2006 \u{b7} 1:57 \u{b7} TMDB 14784"
        );
        assert_eq!(case.candidates[1].when(), "2019, short film");
        assert_eq!(review(vec![]).summary(), "6 files in 1 library");
    }

    #[test]
    fn a_choice_says_what_it_changes() {
        let mut effect = Effect {
            files: 1,
            ..Effect::default()
        };
        let first = "1 file gets its title, artwork and details. Nobody has \
                     watched it yet, so no history moves.";
        assert_eq!(effect.say(), first);
        effect.joins = Some("The Fall (2006)".into());
        (effect.files, effect.people) = (3, 2);
        let joins = "3 files join The Fall (2006), which is in the library. \
                     What 2 people watched moves along.";
        assert_eq!(effect.say(), joins);
    }

    #[test]
    fn catalog_review_approved_title_attaches_without_an_ordinary_retitle_preview()
     {
        let mut desk = ReviewDesk::default();
        let list = desk.open(Group::Unmatched).remove(0);
        let id = Uuid::from_u128(1).to_string();
        let (asked, _) = answer(
            &mut desk,
            &list,
            Heard::List(review(vec![item(&id, "The Fall")])),
        );
        let mut approved = case(&id);
        let release = Uuid::from_u128(246);
        approved.item.group = Group::Decided;
        approved.local_title = Some(LocalTitle {
            item: release,
            stamp: 100,
            tmdb: None,
        });
        approved.can = vec![Verdict::Undo];
        let (effects, _) =
            answer(&mut desk, &asked[0], Heard::Case(Box::new(approved)));
        assert!(effects.is_empty());
        assert!(desk.progress_dialog().is_none());
        let (label, action) = desk.lead().unwrap();
        assert!(label.starts_with("Attach metadata"));
        assert_eq!(
            action,
            Verdict::Attach {
                item: release,
                stamp: 100,
                tmdb: 14784
            }
        );
        assert!(
            desk.decide(Verdict::Attach {
                item: release,
                stamp: 99,
                tmdb: 14784
            })
            .is_empty()
        );
        assert_eq!(desk.decide(action).len(), 1);
    }

    #[test]
    fn the_next_file_is_open_as_soon_as_one_is_decided() {
        let mut desk = ReviewDesk::default();
        let list = desk.open(Group::Unmatched).remove(0);
        assert!(list.path.ends_with("?group=unmatched"));
        let all = vec![item("a", "The Fall"), item("b", "Extras")];
        let (asked, _) = answer(&mut desk, &list, Heard::List(review(all)));
        assert!(asked[0].path.ends_with("/review/a"), "the first is open");
        let (asked, _) =
            answer(&mut desk, &asked[0], Heard::Case(Box::new(case("a"))));
        assert!(asked[0].path.ends_with("/a/effect?tmdb=14784"));
        assert_eq!(desk.chosen().unwrap().tmdb, 14_784, "the best one");
        assert_eq!(desk.lead().unwrap().0, "Use The Fall (2006)");
        assert_eq!(desk.others(), [("Ignore", Verdict::Ignore)]);
        assert_eq!(desk.choose(14_784), [], "it is chosen already");
        desk.choose(9);
        let late = Effect {
            files: 1,
            ..Effect::default()
        };
        answer(&mut desk, &asked[0], Heard::Effect(late));
        assert_eq!(desk.effect(), None, "that is what the other one changes");

        let sent = desk.decide(Verdict::Choose { tmdb: 9 }).remove(0);
        let body = sent.body.as_deref().unwrap();
        let expected = r#"{"ids":["a"],"verdict":{"do":"choose","tmdb":9}}"#;
        assert_eq!(body, expected);
        assert_eq!(desk.decide(Verdict::Ignore), [], "one after the other");
        let done = Decided {
            done: vec!["a".into()],
            refused: vec![],
        };
        let (asked, told) = answer(&mut desk, &sent, Heard::Decided(done));
        assert_eq!(told.unwrap().text, "The Fall: corrected");
        assert!(desk.is_picked("b"));
        assert!(asked[0].path.ends_with("/review/b"));
        // Both answers count, whichever comes first.
        let left = review(vec![item("b", "Extras")]);
        let (none, _) = answer(&mut desk, &asked[1], Heard::List(left));
        assert_eq!(none, []);
        let open = Heard::Case(Box::new(case("b")));
        answer(&mut desk, &asked[0], open);
        assert!(desk.case().is_some());
    }

    #[test]
    fn a_decision_that_ends_leaves_what_somebody_opened_meanwhile() {
        let mut desk = ReviewDesk::default();
        let list = desk.open(Group::Unmatched).remove(0);
        let all = ["a", "b", "c"].map(|id| item(id, id)).to_vec();
        answer(&mut desk, &list, Heard::List(review(all)));
        let done = || {
            Heard::Decided(Decided {
                done: vec!["a".into()],
                refused: vec![],
            })
        };
        let sent = desk.decide(Verdict::Ignore).remove(0);
        let asked = desk.pick("c".into()).remove(0);
        answer(&mut desk, &asked, Heard::Case(Box::new(case("c"))));
        desk.type_find("Extras".into());
        let (asked, told) = answer(&mut desk, &sent, done());
        assert_eq!(told.unwrap().text, "a: ignored");
        assert_eq!(asked.len(), 1, "only the list has changed");
        assert!(desk.case().is_some_and(|case| case.item.id == "c"));
        assert_eq!(desk.find(), "Extras");

        // One that is done does not stay with those that were added to it.
        desk.pick("b".into());
        let sent = desk.decide(Verdict::Ignore).remove(0);
        desk.also("c".into());
        let ended = Decided {
            done: vec!["b".into()],
            refused: vec![],
        };
        let (asked, _) = answer(&mut desk, &sent, Heard::Decided(ended));
        assert!(asked[0].path.ends_with("/review/c"));
        assert!(!desk.is_picked("b"));

        // What was refused stays open.
        let sent = desk.decide(Verdict::Ignore).remove(0);
        let refused = Refused {
            id: "c".into(),
            why: "TMDB does not answer".into(),
        };
        let ended = Decided {
            done: vec![],
            refused: vec![refused],
        };
        let (asked, _) = answer(&mut desk, &sent, Heard::Decided(ended));
        assert_eq!(asked.len(), 1);
        assert!(desk.is_picked("c"));
    }

    #[test]
    fn a_decision_far_down_does_not_shorten_the_list() {
        let page = |from: usize, next: Option<&str>| {
            let ids = (from..from + 3).map(|at| at.to_string());
            let mut page = review(ids.map(|id| item(&id, &id)).collect());
            page.next = next.map(String::from);
            page
        };
        let mut desk = ReviewDesk::default();
        let list = desk.open(Group::Unmatched).remove(0);
        answer(&mut desk, &list, Heard::List(page(1, Some("3"))));
        let more = desk.go_back().remove(0);
        answer(&mut desk, &more, Heard::List(page(4, Some("6"))));
        for (done, next) in [("5", "6"), ("6", "4")] {
            desk.pick(done.into());
            let sent = desk.decide(Verdict::Ignore).remove(0);
            let ended = Decided {
                done: vec![done.into()],
                refused: vec![],
            };
            let (asked, told) = answer(&mut desk, &sent, Heard::Decided(ended));
            assert_eq!(told.unwrap().text, format!("{done}: ignored"));
            assert!(desk.is_picked(next));
            // One has come in the meantime.
            let mut news = page(0, Some("2"));
            news.items[0].id = "new".into();
            let list = asked.last().unwrap();
            answer(&mut desk, list, Heard::List(news));
            assert!(desk.is_picked(next));
        }
        let known = desk.known().unwrap();
        let ids = |known: &Review| {
            let ids = known.items.iter().map(|item| item.id.clone());
            ids.collect::<Vec<_>>().join(" ")
        };
        assert_eq!(ids(known), "new 1 2 3 4");
        assert_eq!(known.next.as_deref(), Some("6"));
        // A list that ends is all there is.
        let list = desk.list(None);
        answer(&mut desk, &list, Heard::List(page(1, None)));
        assert_eq!(ids(desk.known().unwrap()), "1 2 3");
    }

    #[test]
    fn catalog_local_video_selecting_a_series_respects_library_versions_and_visible_rows()
     {
        let mut desk = ReviewDesk::default();
        let list = desk.open(Group::Unmatched).remove(0);
        let snow = Some(Uuid::from_u128(1));
        let tide = Some(Uuid::from_u128(2));
        let rows = [
            ("a", 1, snow),
            ("b", 1, snow),
            ("c", 1, tide),
            ("d", 1, None),
            ("e", 2, snow),
            ("f", 1, snow),
            ("g", 1, None),
        ]
        .map(|(id, library, series)| Item {
            library: Uuid::from_u128(library),
            local_version: (id != "f").then_some(12),
            local_episode_of: series,
            ..item(id, "Harbor")
        });
        answer(&mut desk, &list, Heard::List(review(rows.to_vec())));
        assert!(desk.related_label().unwrap().contains("2 episodes"));
        assert!(desk.pick_related().is_empty());
        assert_eq!(desk.picked, ["a", "b"]);
        assert!(desk.related_label().is_none());
        assert!(!desk.is_deciding());
        assert!(matches!(
            desk.lead(),
            Some((_, Verdict::PublishLocal { .. }))
        ));
        desk.pick("f".into());
        assert!(desk.related_label().is_none());
        desk.pick("d".into());
        assert!(desk.related_label().unwrap().contains("2 local titles"));
        assert!(desk.pick_related().is_empty());
        assert_eq!(desk.picked, ["d", "g"]);
    }

    #[test]
    fn a_late_batch_approval_stays_out_of_the_marker_editor() {
        let mut desk = ReviewDesk::default();
        let list = desk.open(Group::Unmatched).remove(0);
        let rows = ["a", "b", "c"].map(|id| Item {
            local_version: Some(4),
            local_episode_of: Some(Uuid::from_u128(1)),
            ..item(id, "Harbor")
        });
        answer(&mut desk, &list, Heard::List(review(rows.to_vec())));
        desk.pick_related();
        let (_, verdict) = desk.lead().unwrap();
        let sent = desk.decide(verdict).remove(0);
        let library = Uuid::from_u128(2);
        desk.open_markers(library, true);
        let result = Decided {
            done: vec!["a".into(), "b".into(), "c".into()],
            refused: vec![],
        };
        let (requests, told) = answer(&mut desk, &sent, Heard::Decided(result));
        assert!(requests.is_empty());
        assert!(!told.unwrap().wrong);
        assert!(!desk.is_deciding());
        assert!(desk.related_label().is_none());
        assert_eq!(desk.markers.library(), Some(library));
        assert!(desk.markers.busy());
        let list = desk
            .select_library(Some(library), Some(crate::libraries::Kind::Series))
            .remove(0);
        assert!(desk.markers.library().is_none());
        assert!(matches!(list.ask, Ask::Review(_, About::List { .. })));
    }

    #[test]
    fn catalog_local_video_batch_requires_a_version_for_every_selected_release()
    {
        let mut desk = ReviewDesk::default();
        let list = desk.open(Group::Unmatched).remove(0);
        let all = ["a", "b", "c"]
            .map(|id| Item {
                group: Group::Unmatched,
                local_version: (id != "c").then_some(if id == "a" {
                    1
                } else {
                    2
                }),
                ..item(id, id)
            })
            .to_vec();
        let page = review(all);
        answer(&mut desk, &list, Heard::List(page));
        desk.also("b".into());
        let (_, action) = desk.lead().unwrap();
        let Verdict::PublishLocal { versions } = &action else {
            panic!("missing approval")
        };
        assert_eq!(versions.get("a"), Some(&1));
        assert_eq!(versions.get("b"), Some(&2));
        desk.also("c".into());
        assert!(!desk.can().contains(&action));
        assert!(desk.decide(action).is_empty());
    }

    #[test]
    fn several_are_decided_together_and_a_refusal_says_why() {
        let mut desk = ReviewDesk::default();
        let list = desk.open(Group::Doubtful).remove(0);
        let all = ["a", "b", "c"].map(|id| item(id, id)).to_vec();
        answer(&mut desk, &list, Heard::List(review(all)));
        assert_eq!(desk.also("c".into()), [], "nothing to compare");
        assert_eq!(desk.picked().count(), 2);
        assert!(desk.case().is_none());
        let can = desk.can();
        assert!(can.contains(&Verdict::Confirm));
        assert!(
            !can.contains(&Verdict::ChooseBest),
            "nothing fits them well"
        );
        assert_eq!(desk.lead().unwrap().1, Verdict::Confirm);
        let sent = desk.decide(Verdict::Confirm).remove(0);
        let refused = Refused {
            id: "c".into(),
            why: "It is gone".into(),
        };
        let ended = Decided {
            done: vec!["a".into()],
            refused: vec![refused],
        };
        let (_, told) = answer(&mut desk, &sent, Heard::Decided(ended));
        let expected = Told {
            text: "c: It is gone.".into(),
            wrong: true,
        };
        assert_eq!(told, Some(expected));
        let left = desk
            .known()
            .unwrap()
            .items
            .iter()
            .map(|one| one.id.as_str());
        assert_eq!(left.collect::<Vec<_>>(), ["b", "c"]);
    }

    #[test]
    fn what_is_too_short_for_a_film_is_kept_as_a_trailer_first() {
        let mut desk = ReviewDesk::default();
        let list = desk.open(Group::Doubtful).remove(0);
        let short = |id| Item {
            is_short: true,
            ..item(id, id)
        };
        let all = vec![short("a"), short("b"), item("c", "c")];
        let (asked, _) = answer(&mut desk, &list, Heard::List(review(all)));
        let mut promo = case("a");
        promo.now = Some(14_784);
        promo.can = vec![Verdict::Ignore, Verdict::Confirm, Verdict::Trailer];
        assert!(promo.as_trailer().is_some());
        answer(&mut desk, &asked[0], Heard::Case(Box::new(promo)));
        let keep = ("Keep as trailer".to_owned(), Verdict::Trailer);
        assert_eq!(desk.lead(), Some(keep.clone()));
        let words = |desk: &ReviewDesk| {
            let others = desk.others().into_iter().map(|(word, _)| word);
            others.collect::<Vec<_>>()
        };
        assert_eq!(words(&desk), ["Ignore", "It is right"]);
        // It can also be another film.
        desk.choose(9);
        assert_eq!(desk.lead().unwrap().0, "Use The Fall (2019)");
        assert_eq!(words(&desk), ["Ignore", "Keep as trailer"]);

        desk.also("b".into());
        assert_eq!(desk.lead(), Some(keep));
        assert_eq!(words(&desk), ["Look again", "Ignore", "It is right"]);
        let sent = desk.decide(Verdict::Trailer).remove(0);
        let body = r#"{"ids":["a","b"],"verdict":{"do":"trailer"}}"#;
        assert_eq!(sent.body.as_deref(), Some(body));
        desk.also("c".into());
        assert!(!desk.can().contains(&Verdict::Trailer));
        let done = Decided {
            done: vec!["a".into(), "b".into()],
            refused: vec![],
        };
        let (_, told) = answer(&mut desk, &sent, Heard::Decided(done));
        assert_eq!(told.unwrap().text, "a and one more: kept as trailers");
    }

    #[test]
    fn catalog_audio_moves_open_the_music_review_queue() {
        use ferrex_api_types::api::types::catalog::{
            ReviewLocal, ReviewLocalRequest,
        };
        let library = Uuid::from_u128(5);
        let mut desk = ReviewDesk::default();
        let list = desk.open_library(None).remove(0);
        let mut found = Review::default();
        let release = ReleaseCount {
            library,
            name: "Records".into(),
            pending: 0,
            repairs: 0,
            music: 0,
            music_decided: 0,
            moves: 2,
        };
        assert!(release.label().contains("2 possible recording moves"));
        found.releases.push(release);
        assert_eq!(found.open(), 2);
        answer(&mut desk, &list, Heard::List(found));
        let start = desk.select_library(Some(library), None).remove(0);
        let form: ReviewLocalRequest =
            serde_json::from_str(start.body.as_deref().unwrap()).unwrap();
        assert!(desk.local.music && desk.local.moving);
        assert_eq!(
            form.action,
            ReviewLocal::Moves {
                query: String::new(),
                after: None
            }
        );
    }
    #[test]
    fn catalog_review_surfaces_waiting_releases_without_file_names() {
        use ferrex_api_types::api::types::catalog::{
            ReviewLocal, ReviewLocalRequest,
        };
        let library = Uuid::from_u128(6);
        for pending in [0, 3] {
            let mut desk = ReviewDesk::default();
            let list = desk.open_library(None).remove(0);
            let mut found = Review::default();
            let release = ReleaseCount {
                library,
                name: "Screening".into(),
                pending,
                repairs: 1,
                music: 0,
                music_decided: 0,
                moves: 0,
            };
            assert!(release.label().contains("1 for repair"));
            found.releases.push(release);
            assert_eq!(found.open(), pending + 1);
            assert!(found.summary().contains("to review"));
            answer(&mut desk, &list, Heard::List(found));
            let start = desk.select_library(Some(library), None).remove(0);
            let form: ReviewLocalRequest =
                serde_json::from_str(start.body.as_deref().unwrap()).unwrap();
            assert_eq!(form.library, library);
            assert_eq!(
                form.action,
                if pending == 0 {
                    ReviewLocal::Repairs {
                        query: String::new(),
                        after: None,
                    }
                } else {
                    ReviewLocal::Awaiting {
                        query: String::new(),
                        after: None,
                    }
                }
            );
            assert!(
                desk.select_library(None, None)
                    .iter()
                    .all(|r| r.path.starts_with(REVIEW))
            );
            assert!(!desk.local.visible());
        }
    }

    #[test]
    fn the_page_opens_where_something_waits() {
        let mut desk = ReviewDesk::default();
        let list = desk.open_library(None).remove(0);
        let mut found = review(vec![]);
        found.groups = vec![
            Counted {
                group: Group::Unmatched,
                count: 0,
            },
            Counted {
                group: Group::Details,
                count: 3,
            },
            Counted {
                group: Group::Decided,
                count: 9,
            },
        ];
        let nothing = Heard::List(found.clone());
        let (asked, _) = answer(&mut desk, &list, nothing.clone());
        assert!(asked[0].path.ends_with("?group=details"));
        assert_eq!(answer(&mut desk, &asked[0], nothing.clone()).0, []);
        // Whoever opens an empty group wants to see that it is empty.
        let list = desk.open(Group::Unmatched).remove(0);
        assert_eq!(answer(&mut desk, &list, nothing).0, []);
        assert_eq!(desk.group(), Group::Unmatched);
    }

    #[test]
    fn the_chosen_title_is_always_among_those_side_by_side() {
        let mut desk = ReviewDesk::default();
        let list = desk.open(Group::Unmatched).remove(0);
        let all = review(vec![item("a", "The Fall")]);
        let (asked, _) = answer(&mut desk, &list, Heard::List(all));
        let mut many = case("a");
        let titles = 1..=5_u64;
        many.candidates =
            titles.map(|at| title(at, 2000, 100, Fits::Same)).collect();
        answer(&mut desk, &asked[0], Heard::Case(Box::new(many)));
        let numbers = |(beside, others): (Vec<&Candidate>, Vec<&Candidate>)| {
            let numbers = |some: Vec<&Candidate>| {
                some.iter().map(|one| one.tmdb).collect::<Vec<_>>()
            };
            (numbers(beside), numbers(others))
        };
        assert_eq!(numbers(desk.beside(2)), (vec![1, 2], vec![3, 4, 5]));
        desk.choose(4);
        assert_eq!(numbers(desk.beside(2)), (vec![1, 4], vec![2, 3, 5]));
        assert_eq!(numbers(desk.beside(0)), (vec![4], vec![1, 2, 3, 5]));
        assert_eq!(numbers(desk.beside(9)), (vec![1, 2, 3, 4, 5], vec![]));
    }

    #[test]
    fn a_search_replaces_the_titles_until_it_is_cleared() {
        let mut desk = ReviewDesk::default();
        let list = desk.open(Group::Unmatched).remove(0);
        let all = review(vec![item("a", "The Fall")]);
        let (asked, _) = answer(&mut desk, &list, Heard::List(all));
        answer(&mut desk, &asked[0], Heard::Case(Box::new(case("a"))));
        assert_eq!(desk.type_find("fall & rise".into()), []);
        let sent = desk.search().remove(0);
        assert!(sent.path.ends_with("/a/search?for=fall%20%26%20rise"));
        let other = vec![title(77, 2001, 90, Fits::Close)];
        answer(&mut desk, &sent, Heard::Titles(other));
        assert_eq!(desk.chosen().unwrap().tmdb, 77);
        let asked = desk.type_find(String::new()).remove(0);
        assert!(asked.path.ends_with("/a/effect?tmdb=14784"));
        assert_eq!(desk.titles().len(), 2);
        assert_eq!(desk.chosen().unwrap().tmdb, 14_784);
    }
}
