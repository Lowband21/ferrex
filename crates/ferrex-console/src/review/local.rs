//! Shared web and desktop Review editor for a verified local library.
//! Each preview is tied to the exact fields and item revisions it compared.
use super::{About, Ask, Method, Request, Trouble};
use crate::libraries::Kind;
use ferrex_api_types::api::types::catalog::{
    LocalCorrection, LocalReviewPage, LocalRevision, LookupSource, Marker,
    MarkerKind, MoveDecision, MoveReason, ReviewLocal, ReviewLocalRequest,
    ReviewVersion, ReviewedLocal,
};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// Only available with permission to decide matches.
pub const PATH: &str = "/api/v1/admin/review/local";

/// Supported fields and whether they name a single file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Field {
    Title,
    Collection,
    Franchise,
    Artist,
    AlbumArtist,
    Number,
    Volume,
    Absolute,
    Story,
    Broadcast,
    DiscOrder,
    Chronological,
    Released,
    Optional,
    Film,
    Alias,
    Recording,
    Timing,
    Cover,
    EpisodeKey,
    Cut,
    Timeline,
    PreferredCut,
    Scenes,
}

impl Field {
    /// Readable, stable form label on both console hosts.
    pub fn label(self, music: bool) -> &'static str {
        match self {
            Self::Title => "Title",
            Self::Collection => {
                if music {
                    "Album"
                } else {
                    "Series"
                }
            }
            Self::Franchise => "Franchise (enter - to detach)",
            Self::Artist => "Track artist",
            Self::AlbumArtist => "Album artist",
            Self::Number => {
                if music {
                    "Track number"
                } else {
                    "Episode label"
                }
            }
            Self::Volume => {
                if music {
                    "Disc number"
                } else {
                    "Season (0 for specials)"
                }
            }
            Self::Absolute => "Absolute episode",
            Self::Story => "Story position",
            Self::DiscOrder => "Disc order position",
            Self::Chronological => "Chronological position",
            Self::Broadcast => "Broadcast position",
            Self::Released => "Release date (YYYY-MM-DD)",
            Self::Optional => "Optional extra (yes/no)",
            Self::Film => "Film (yes/no)",
            Self::EpisodeKey => "Shared episode ID within this library",
            Self::Cut => "Version label",
            Self::Timeline => "Identical source clock ID (only if verified)",
            Self::Scenes => {
                "Replace markers (OP 0:20-1:50, ED 20:00-21:30 or none)"
            }
            Self::PreferredCut => "Prefer this version (yes/no)",
            Self::Alias => "Also known as",
            Self::Recording => "Shared recording key",
            Self::Timing => "Matching timeline (yes/no)",
            Self::Cover => "Use this cover for the group (yes/no)",
        }
    }
    fn single(self) -> bool {
        matches!(
            self,
            Self::Number
                | Self::Title
                | Self::Story
                | Self::Broadcast
                | Self::DiscOrder
                | Self::Chronological
                | Self::Released
                | Self::Absolute
                | Self::Cover
                | Self::PreferredCut
                | Self::EpisodeKey
                | Self::Timeline
                | Self::Scenes
        )
    }
}

/// Commands from one active Review page.
#[derive(Clone, Debug)]
pub enum Action {
    Query(String),
    TmdbTitle(String),
    EpisodeGroup(String),
    CheckTmdb,
    BrowseTmdb,
    UseTmdb(usize),
    Find,
    Edited,
    /// Show matches that the scanner verified with TMDB.
    Automatic,
    /// List files that cannot yet be matched.
    Repairs,
    /// Compare verified recordings with missing copies.
    Moves,
    /// Ask for confirmation without sending the decision.
    ChooseMove(ReviewVersion, MoveDecision),
    /// Send the pending decision for this proposal and revision.
    AcceptMove(Uuid),
    Awaiting,
    Next,
    Select(Uuid),
    All,
    Edit(Field, String),
    Preview,
    Lookup,
    DetectScenes,
    Retag,
    Undo,
    Reset,
    Apply,
    Cancel,
}

/// A possible recording transfer with a separate confirmation step.
pub struct MoveCard<'a> {
    /// File and release details from the current scan.
    pub incoming: &'a str,
    /// Why the scanner could not decide automatically.
    pub reason: &'static str,
    /// Earlier release, permitted selection and current decision.
    pub choices: Vec<(&'a str, Option<Action>, bool)>,
    /// Offer to create a new recording.
    pub separate: Action,
    /// Withdraw an outstanding decision before the next scan.
    pub clear: Option<Action>,
    /// Whether a separate import is already requested.
    pub separated: bool,
    /// Prompt and action for the selected decision.
    pub confirmation: Option<(String, Action)>,
}

/// A single bounded selection, with the only committable preview.
#[derive(Default, Debug)]
pub struct Editor {
    library: Option<Uuid>,
    serial: u64,
    page: Option<LocalReviewPage>,
    pending: Option<ReviewLocal>,
    preview: Option<(ReviewLocal, LocalReviewPage)>,
    selected: BTreeSet<Uuid>,
    fields: BTreeMap<Field, String>,
    /// Current filename, title or credit filter.
    pub query: String,
    /// Explicit lookup values stay separate from the local filename filter.
    pub tmdb_title: String,
    pub choices: Vec<ferrex_api_types::api::types::catalog::TmdbChoice>,
    pub episode_group: String,
    /// Limit to files with overrides.
    pub edited: bool,
    /// Search only releases that still need a decision.
    pub awaiting: bool,
    /// Browse published automatic TMDB matches separately.
    pub automatic: bool,
    /// Files that need attention on disk before they can be matched.
    pub repairing: bool,
    /// Whether the page lists possible recording moves.
    pub moving: bool,
    confirmation: Option<(ReviewVersion, MoveDecision)>,
    /// Whether the current library uses music tags.
    pub music: bool,
    /// Outcome for this selection.
    pub notice: Option<String>,
}

impl Editor {
    pub(super) fn close(&mut self) {
        *self = Self {
            serial: self.serial.wrapping_add(1),
            ..Self::default()
        };
    }
    pub(super) fn open(&mut self, library: Uuid, kind: Kind) -> Vec<Request> {
        self.library = Some(library);
        self.music = kind == Kind::Music;
        self.act(Action::Find)
    }

    pub(super) fn mark_progress(
        &mut self,
        impact: &ferrex_api_types::api::types::catalog::ProgressPreview,
    ) {
        let Some(page) = self.page.as_mut() else {
            return;
        };
        for row in &mut page.entries {
            if impact.rows.iter().any(|r| {
                (r.item == row.target.id
                    || r.additional.contains(&row.target.id))
                    && !r.excluded
                    && r.skipped.is_none()
            }) {
                row.joined=impact.change==ferrex_api_types::api::types::catalog::ProgressChange::Merge;
            }
        }
    }

    pub(super) fn progress_releases(
        &self,
    ) -> Option<(Uuid, super::progress::ProgressSource)> {
        if self.music
            || self.busy()
            || self.selected.is_empty()
            || self.preview.is_some()
        {
            return None;
        }
        if !self
            .rows()
            .iter()
            .any(|r| self.picked(r.target.id) && (r.progress_match || r.joined))
        {
            return None;
        }
        let selected: Vec<_> = self
            .rows()
            .iter()
            .filter(|r| {
                self.picked(r.target.id) && (!r.awaiting_review || r.joined)
            })
            .map(|r| r.target.clone())
            .collect();
        if selected.len() != self.selected.len() {
            return None;
        }
        Some((
            self.library?,
            super::progress::ProgressSource::Releases { selected },
        ))
    }

    /// Whether the file list is in this editor.
    pub fn visible(&self) -> bool {
        self.library.is_some()
    }
    /// True while a read or mutation is in flight.
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
    /// True when an additional page is available.
    pub fn more(&self) -> bool {
        self.page.as_ref().is_some_and(|p| p.next.is_some())
    }
    /// Current file list, including the version to preview.
    pub fn rows(&self) -> &[ReviewedLocal] {
        if self.repairing || self.moving {
            return &[];
        }
        self.page.as_ref().map_or(&[], |p| p.entries.as_slice())
    }
    /// Offer the move list while open or when proposals exist.
    pub fn show_moves(&self) -> bool {
        self.music
            && (self.moving || self.page.as_ref().is_some_and(|p| p.has_moves))
    }
    /// Confirmed and pending decisions on the current page.
    pub fn move_cards(&self) -> impl Iterator<Item = MoveCard<'_>> {
        self.page.iter().filter(|_|self.music && self.moving).flat_map(|page|page.moves.iter()).map(|row|{
            let reason=match row.preview.reason{
                MoveReason::Release=>"The audio matches. Check the release and track before carrying over any listening history.",
                MoveReason::Several=>"More than one file has this audio. Check both locations and the release before choosing.",
                MoveReason::Unavailable=>"Check the previous library folder. Reconnect an empty drive and scan again if a location is unavailable.",
                MoveReason::Incomplete=>"Ferrex could not verify a compatible timeline and metadata. Repair the source or import it separately.",
                MoveReason::Overflow=>"More than 32 earlier recordings have this audio. Only the first 32 are shown. Restore missing files and scan again to narrow the list.",
            };
            let choose=|decision|Action::ChooseMove(row.target.clone(),decision);
            let choices=row.preview.earlier.iter().map(|old|{
                let action=MoveDecision::Retain(old.item);
                (old.label.as_str(),old.selectable.then(||choose(action.clone())),row.decision.as_ref()==Some(&action))
            }).collect();
            let confirmation=self.confirmation.as_ref().filter(|(v,_)|*v==row.target).and_then(|(v,d)|{
                let body=match d{
                    MoveDecision::Retain(item)=>{
                        let old=row.preview.earlier.iter().find(|o|o.item==*item && o.selectable)?;
                        format!("Keep the favorites, listening history and playlist entries for {} with the incoming file on the next scan?",old.label)
                    }
                    MoveDecision::Separate=>"Import a new recording with no listening history on the next scan? Existing playlists keep pointing to the earlier recording.".into(),
                    MoveDecision::Clear=>"Withdraw this choice before the next scan?".into(),
                };
                Some((body,Action::AcceptMove(v.id)))
            });
            MoveCard{incoming:&row.preview.incoming,reason,choices,
                separate:choose(MoveDecision::Separate),separated:matches!(row.decision,Some(MoveDecision::Separate)),
                clear:row.decision.is_some().then(||choose(MoveDecision::Clear)),confirmation}
        })
    }

    /// Offer the repair list while open or when a file needs attention.
    pub fn show_repairs(&self) -> bool {
        !self.music
            && (self.repairing
                || self.page.as_ref().is_some_and(|p| p.has_repairs))
    }
    /// Relative filename, problem and recommended next step.
    pub fn repair_rows(
        &self,
    ) -> impl Iterator<Item = (&str, &'static str, &'static str)> {
        use ferrex_api_types::api::types::catalog::RepairReason::*;
        self.page.iter().filter(|_|self.repairing).flat_map(|p|p.repairs.iter()).map(|row|{
            let (reason,action)=match row.reason {
                Probe=>("Could not read media","Check that Ferrex can read the complete file, then rescan."),
                Metadata=>("Invalid metadata","Correct the NFO or Ferrex sidecar and rescan."),
                Format=>("Incompatible file","Check for a playable video stream and rescan."),
                Replacement=>("File changed","Restore the original file to retain its history. Put a different release at a new path, then rescan."),
            };
            (row.filename.as_str(),reason,action)
        })
    }
    /// Whether the server can list automatically verified releases.
    pub fn automatic_filter(&self) -> bool {
        !self.music && self.page.as_ref().is_some_and(|p| p.automatic_filter)
    }

    /// Whether the scanner used an exact title or a supplied ID.
    pub fn automatic_label(&self, row: &ReviewedLocal) -> Option<&'static str> {
        match row.verified_with_id? {
            true => Some("Automatic · TMDB ID"),
            false => Some("Automatic · Exact title"),
        }
    }

    /// A brief label for the file list and an explanation in the editor.
    /// A diagnostic belongs to a pending scan, not a saved correction.
    pub fn hold(
        &self,
        row: &ReviewedLocal,
    ) -> Option<(&'static str, &'static str)> {
        use ferrex_api_types::api::types::catalog::TmdbIssue::*;
        if !row.awaiting_review {
            return None;
        }
        Some(match row.lookup_issue? {
            Query | Selection => (
                "Check release",
                "Check the title, year, episode numbers and any cuts. This release needs a manual match.",
            ),
            Title => (
                "Check title",
                "TMDB did not return a single exact title. Compare the year and alternate names with Find titles.",
            ),
            Order => (
                "Check order",
                "Check the series, season and episode against the release order. Use Find episode orders for a different numbering scheme.",
            ),
            Identity => (
                "Check evidence",
                "The file or its references changed or disagree with the catalog. Verify this file separately before applying changes.",
            ),
            NotFound => (
                "Missing reference",
                "TMDB could not find the ID or season. Check the title and episode order.",
            ),
            Credentials => (
                "Check provider",
                "Check the current TMDB key in Metadata, then scan again.",
            ),
            Throttled => (
                "Rate limited",
                "TMDB asked Ferrex to wait. Try a later scan or check the file locally.",
            ),
            Timeout | Unavailable => (
                "Provider unavailable",
                "Ferrex could not complete the lookup. Try a later scan or check the file locally.",
            ),
        })
    }

    /// Selection in presentation order.
    pub fn picked(&self, id: Uuid) -> bool {
        self.selected.contains(&id)
    }
    /// Number of selected files.
    pub fn count(&self) -> usize {
        self.selected.len()
    }
    /// Confirmation can affect one recording at a time.
    pub fn publishing(&self) -> bool {
        !self.music
            && self
                .rows()
                .iter()
                .any(|row| self.picked(row.target.id) && row.awaiting_review)
    }
    pub fn apply_label(&self) -> &'static str {
        if self.publishing() {
            "Publish selection"
        } else {
            "Apply corrections"
        }
    }
    pub fn preview_label(&self) -> &'static str {
        if self.publishing() {
            "Preview publication"
        } else {
            "Preview"
        }
    }
    pub fn retag_label(&self) -> Option<&'static str> {
        if !self.music || self.count() != 1 {
            return None;
        }
        let confirmed = self
            .rows()
            .iter()
            .find(|r| self.picked(r.target.id))?
            .retain_audio?;
        Some(if confirmed {
            "Preview withdrawing confirmation"
        } else {
            "Preview keeping this recording’s history"
        })
    }
    pub fn browse_label(&self) -> &'static str {
        if self.tmdb_title.trim().starts_with("tv/") {
            "Find episode orders"
        } else {
            "Find titles"
        }
    }

    pub fn can_browse(&self) -> bool {
        let query = self.tmdb_title.trim();
        self.tmdb_enabled()
            && self.count() > 0
            && !query.is_empty()
            && !query.starts_with("movie/")
    }

    pub fn tmdb_enabled(&self) -> bool {
        !self.music
            && self.page.as_ref().is_some_and(|page| {
                matches!(
                    page.source,
                    Some(LookupSource::Tmdb | LookupSource::ShokoAndTmdb)
                )
            })
    }
    /// Provider labels are only offered for the configured library.
    pub fn lookup(&self) -> Option<&'static str> {
        match self.page.as_ref()?.source? {
            LookupSource::MusicBrainz if self.music => {
                Some("Check MusicBrainz")
            }
            LookupSource::Shoko | LookupSource::ShokoAndTmdb if !self.music => {
                Some("Check Shoko")
            }
            _ => None,
        }
    }
    /// The preview is discarded on any input or selection change.
    pub fn comparison(&self) -> Option<&[ReviewedLocal]> {
        self.preview.as_ref().map(|(_, p)| p.entries.as_slice())
    }
    /// Ordered controls for this selection.
    pub fn form(&self) -> impl Iterator<Item = (Field, &str)> {
        use Field::*;
        let fields: &[Field] = if self.music {
            &[
                Title,
                Collection,
                Artist,
                AlbumArtist,
                Volume,
                Number,
                Recording,
                Timing,
                Cover,
            ]
        } else {
            &[
                Title,
                Collection,
                Franchise,
                Volume,
                Number,
                Absolute,
                Story,
                Broadcast,
                DiscOrder,
                Chronological,
                Released,
                Alias,
                Optional,
                Film,
                EpisodeKey,
                Cut,
                Timeline,
                PreferredCut,
                Scenes,
                Cover,
            ]
        };
        fields
            .iter()
            .copied()
            .filter(|f| !f.single() || self.count() == 1)
            .map(|field| {
                (field, self.fields.get(&field).map_or("", String::as_str))
            })
    }

    fn changes(&self) -> Option<LocalCorrection> {
        fn choice(text: &str) -> Option<bool> {
            match text.to_lowercase().as_str() {
                "yes" | "true" => Some(true),
                "no" | "false" => Some(false),
                _ => None,
            }
        }
        let mut edit = LocalCorrection::default();
        for (field, text) in self.form() {
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            match field {
                Field::Title => edit.title = Some(text.to_owned()),
                Field::Collection => edit.collection = Some(text.to_owned()),
                Field::Franchise => {
                    edit.franchise = Some(if text == "-" {
                        String::new()
                    } else {
                        text.to_owned()
                    })
                }
                Field::Artist => edit.artist = Some(text.to_owned()),
                Field::AlbumArtist => edit.album_artist = Some(text.to_owned()),
                Field::Volume => edit.volume = Some(text.parse().ok()?),
                Field::Number => edit.number = Some(text.to_owned()),
                Field::Story => edit.story = Some(text.parse().ok()?),
                Field::Broadcast => edit.broadcast = Some(text.parse().ok()?),
                Field::DiscOrder => edit.disc_order = Some(text.parse().ok()?),
                Field::Chronological => {
                    edit.chronological = Some(text.parse().ok()?)
                }
                Field::Released => edit.released = Some(text.parse().ok()?),
                Field::Absolute => edit.absolute = Some(text.to_owned()),
                Field::EpisodeKey => edit.episode_key = Some(text.to_owned()),
                Field::Cut => edit.cut = Some(text.to_owned()),
                Field::Timeline => edit.timeline = Some(text.to_owned()),
                Field::PreferredCut => edit.preferred_cut = Some(choice(text)?),
                Field::Scenes => edit.scenes = Some(parse_markers(text)?),
                Field::Alias => edit.alias = Some(text.to_owned()),
                Field::Recording => edit.recording = Some(text.to_owned()),
                Field::Timing => edit.linked_timing = Some(choice(text)?),
                Field::Film => edit.film = Some(choice(text)?),
                Field::Optional => edit.optional = Some(choice(text)?),
                Field::Cover => edit.prefer_cover = Some(choice(text)?),
            }
        }
        (edit != LocalCorrection::default()).then_some(edit)
    }

    /// Committing a request always requires a live preview receipt.
    pub fn act(&mut self, action: Action) -> Vec<Request> {
        let Some(library) = self.library else {
            return vec![];
        };
        if self.busy() {
            return vec![];
        }
        self.notice = None;
        if !matches!(action, Action::AcceptMove(_)) {
            self.confirmation = None;
        }
        if !matches!(action, Action::Apply) {
            self.preview = None;
        }
        // A catalog result can only fill this form. It never grants an
        // Apply action or changes the selected local files.
        if let Action::UseTmdb(index) = &action {
            if let Some(choice) = self.choices.get(*index)
                && self.tmdb_enabled()
            {
                self.tmdb_title = choice.query.clone();
                self.episode_group = choice.group.clone().unwrap_or_default();
                self.notice = Some(format!(
                    "{} selected. Check TMDB to preview the files.",
                    choice.label
                ));
            }
            self.choices.clear();
            return vec![];
        }
        self.choices.clear();
        let operation = match action {
            Action::UseTmdb(_) => return vec![],
            Action::Cancel => return vec![],
            Action::TmdbTitle(text) => {
                if self.tmdb_enabled() && text.len() <= 256 {
                    if text != self.tmdb_title {
                        self.episode_group.clear();
                    }
                    self.tmdb_title = text;
                }
                return vec![];
            }
            Action::EpisodeGroup(text) => {
                if self.tmdb_enabled() && text.len() <= 64 {
                    self.episode_group = text;
                }
                return vec![];
            }
            Action::ChooseMove(target, decision) => {
                if self.music
                    && self.moving
                    && self.page.as_ref().is_some_and(|p| {
                        p.moves.iter().any(|m| {
                            m.target == target
                                && match &decision {
                                    MoveDecision::Retain(item) => {
                                        m.preview.earlier.iter().any(|o| {
                                            o.selectable && o.item == *item
                                        })
                                    }
                                    MoveDecision::Separate => true,
                                    MoveDecision::Clear => m.decision.is_some(),
                                }
                        })
                    })
                {
                    self.confirmation = Some((target, decision));
                }
                return vec![];
            }
            Action::AcceptMove(id) => {
                let Some((target, decision)) = self.confirmation.take() else {
                    return vec![];
                };
                if !self.moving
                    || target.id != id
                    || !self.page.as_ref().is_some_and(|p| {
                        p.moves.iter().any(|m| m.target == target)
                    })
                {
                    return vec![];
                }
                ReviewLocal::DecideMove { target, decision }
            }
            Action::Query(text) => {
                self.query = text;
                return vec![];
            }
            Action::Select(id) => {
                if self.rows().iter().any(|r| r.target.id == id)
                    && !self.selected.remove(&id)
                {
                    self.selected.insert(id);
                }
                self.fields.clear();
                return vec![];
            }
            Action::All => {
                self.selected = if self.count() == self.rows().len() {
                    BTreeSet::new()
                } else {
                    self.rows().iter().map(|r| r.target.id).collect()
                };
                self.fields.clear();
                return vec![];
            }
            Action::Edit(field, text) => {
                self.fields.insert(field, text);
                return vec![];
            }
            Action::Apply => {
                let Some((mut request, _)) = self.preview.take() else {
                    return vec![];
                };
                if let ReviewLocal::Revise { commit, .. } = &mut request {
                    *commit = true;
                }
                request
            }
            Action::Find
            | Action::Next
            | Action::Edited
            | Action::Awaiting
            | Action::Automatic
            | Action::Repairs
            | Action::Moves => {
                let after = if matches!(action, Action::Next) {
                    let Some(next) = self.page.as_ref().and_then(|p| p.next)
                    else {
                        return vec![];
                    };
                    Some(next)
                } else {
                    None
                };
                if matches!(action, Action::Moves) {
                    if !self.show_moves() {
                        return vec![];
                    }
                    self.moving = !self.moving;
                    self.edited = false;
                    self.automatic = false;
                    self.awaiting = false;
                    self.repairing = false;
                } else if matches!(action, Action::Repairs) {
                    if !self.show_repairs() {
                        return vec![];
                    }
                    self.repairing = !self.repairing;
                    self.edited = false;
                    self.automatic = false;
                    self.awaiting = false;
                } else if matches!(action, Action::Edited) {
                    self.repairing = false;
                    self.moving = false;
                    self.edited = !self.edited;
                    self.automatic = false;
                    self.awaiting = false;
                } else if matches!(action, Action::Automatic) {
                    if !self.automatic_filter() {
                        return vec![];
                    }
                    self.repairing = false;
                    self.automatic = !self.automatic;
                    self.edited = false;
                    self.awaiting = false;
                } else if matches!(action, Action::Awaiting) {
                    if self.music {
                        return vec![];
                    }
                    self.repairing = false;
                    self.awaiting = !self.awaiting;
                    self.automatic = false;
                    self.edited = false;
                }
                self.selected.clear();
                self.fields.clear();
                self.tmdb_title.clear();
                self.episode_group.clear();
                if self.moving {
                    ReviewLocal::Moves {
                        query: self.query.clone(),
                        after,
                    }
                } else if self.repairing {
                    ReviewLocal::Repairs {
                        query: self.query.clone(),
                        after,
                    }
                } else if self.automatic {
                    ReviewLocal::Automatic {
                        query: self.query.clone(),
                        after,
                    }
                } else if self.awaiting {
                    ReviewLocal::Awaiting {
                        query: self.query.clone(),
                        after,
                    }
                } else {
                    ReviewLocal::Find {
                        query: self.query.clone(),
                        after,
                        edited: self.edited,
                    }
                }
            }
            Action::Preview
            | Action::Lookup
            | Action::CheckTmdb
            | Action::BrowseTmdb
            | Action::DetectScenes
            | Action::Retag
            | Action::Undo
            | Action::Reset => {
                if self.selected.is_empty()
                    || (self.publishing()
                        && matches!(action, Action::Undo | Action::Reset))
                {
                    return vec![];
                }
                if self.publishing()
                    && self.rows().iter().any(|row| {
                        self.picked(row.target.id) && !row.awaiting_review
                    })
                {
                    self.notice=Some("Review new releases separately from edits to published ones.".into());
                    return vec![];
                }
                let targets = self
                    .rows()
                    .iter()
                    .filter(|r| self.picked(r.target.id))
                    .map(|r| r.target.clone())
                    .collect();
                let revision = if matches!(action, Action::Retag) {
                    if self.retag_label().is_none() {
                        return vec![];
                    }
                    let keep = self.rows().iter().any(|r| {
                        self.picked(r.target.id)
                            && r.retain_audio == Some(false)
                    });
                    LocalRevision::Retag { keep }
                } else if matches!(action, Action::Undo) {
                    LocalRevision::Undo
                } else if matches!(action, Action::Reset) {
                    LocalRevision::Reset
                } else if matches!(action, Action::DetectScenes) {
                    if self.music || !(3..=6).contains(&self.count()) {
                        return vec![];
                    }
                    LocalRevision::DetectScenes
                } else if matches!(action, Action::BrowseTmdb) {
                    if !self.can_browse() {
                        return vec![];
                    }
                    LocalRevision::BrowseTmdb {
                        query: self.tmdb_title.trim().into(),
                    }
                } else if matches!(action, Action::CheckTmdb) {
                    let title = self.tmdb_title.trim();
                    let group = self.episode_group.trim();
                    if !self.tmdb_enabled() || title.is_empty() {
                        return vec![];
                    }
                    if !group.is_empty()
                        && (group.len() != 24
                            || !group.bytes().all(|b| b.is_ascii_hexdigit()))
                    {
                        self.notice=Some("Use the 24-character TMDB episode group ID or leave it blank for the usual seasons.".into());
                        return vec![];
                    }
                    LocalRevision::CheckTmdb {
                        query: title.to_owned(),
                        group: (!group.is_empty()).then(|| group.to_string()),
                    }
                } else if matches!(action, Action::Preview)
                    && self.tmdb_enabled()
                    && (!self.tmdb_title.trim().is_empty()
                        || !self.episode_group.trim().is_empty())
                {
                    self.notice=Some("Choose Check TMDB to preview that match. Clear the TMDB fields to preview local details instead.".into());
                    return vec![];
                } else if matches!(action, Action::Lookup)
                    && self.lookup().is_some()
                {
                    LocalRevision::Lookup
                } else if matches!(action, Action::Preview)
                    && self.publishing()
                    && self.fields.values().all(|value| value.trim().is_empty())
                {
                    LocalRevision::Publish
                } else if let Some(patch) = self.changes() {
                    LocalRevision::Change(Box::new(patch))
                } else {
                    self.notice = Some("Enter at least one correction. Check numbers and yes/no fields.".into());
                    return vec![];
                };
                ReviewLocal::Revise {
                    targets,
                    revision,
                    commit: false,
                }
            }
        };
        self.serial = self.serial.wrapping_add(1);
        let request = ReviewLocalRequest {
            library,
            action: operation.clone(),
        };
        let Ok(body) = serde_json::to_string(&request) else {
            return vec![];
        };
        self.pending = Some(operation);
        vec![Request {
            ask: Ask::Review(self.serial, About::Local),
            method: Method::Post,
            path: PATH.into(),
            body: Some(body),
        }]
    }

    /// A late reply cannot populate a different library or replace an edit.
    pub(crate) fn hear(
        &mut self,
        serial: u64,
        result: Result<LocalReviewPage, Trouble>,
    ) {
        if self.serial != serial {
            return;
        }
        let Some(action) = self.pending.take() else {
            return;
        };
        let page = match result {
            Ok(page) if self.library == Some(page.library) => page,
            Err(error) if error.is_denied() => {
                self.close();
                return;
            }
            _ => {
                self.notice = Some("Could not confirm this selection. Check the fields or reload the files before trying again.".into());
                return;
            }
        };
        match &action {
            ReviewLocal::Moves { .. } => {
                if page.moves.is_empty() {
                    self.notice = Some(
                        "No possible recording moves for this search.".into(),
                    );
                }
                self.page = Some(page);
            }
            ReviewLocal::DecideMove { target, decision } => {
                let expected = (!matches!(decision, MoveDecision::Clear))
                    .then_some(decision);
                if page.applied
                    && page.moves.len() == 1
                    && let Some(row) = self.page.as_mut().and_then(|p| {
                        p.moves.iter_mut().find(|m| m.target == *target)
                    })
                    && let Some(updated) = page.moves.first()
                    && updated.target.id == target.id
                    && updated.target.revision > target.revision
                    && updated.preview == row.preview
                    && updated.decision.as_ref() == expected
                {
                    *row = updated.clone();
                    self.notice=Some(if expected.is_some(){"Choice saved. Run a full Music scan to recheck the recording and apply it."}
                        else{"Choice withdrawn."}.into());
                } else {
                    self.notice = Some(
                        "Reload these recordings to check the saved choice."
                            .into(),
                    );
                }
            }
            ReviewLocal::Repairs { .. } => {
                if page.repairs.is_empty() {
                    self.notice =
                        Some("No files need repair for this search.".into());
                }
                self.page = Some(page);
            }
            ReviewLocal::Find { .. }
            | ReviewLocal::Awaiting { .. }
            | ReviewLocal::Automatic { .. } => {
                if page.entries.is_empty() {
                    self.notice = Some("No matching files. Check the filter and the latest scan.".into());
                }
                self.page = Some(page);
            }
            ReviewLocal::Revise {
                targets,
                commit,
                revision,
            } => {
                if *commit != page.applied
                    || targets.len() != page.entries.len()
                    || !targets.iter().all(|t| {
                        page.entries.iter().any(|r| {
                            t.id == r.target.id
                                && (*commit
                                    || (t.revision == r.target.revision
                                        && r.proposed.is_some()))
                        })
                    })
                {
                    self.notice =
                        Some("The selection changed. Reload the files.".into());
                    return;
                }
                if let Some(issue) = page.tmdb_issue {
                    use ferrex_api_types::api::types::catalog::TmdbIssue::*;
                    self.notice=Some(match issue {
                        Selection=>"Choose one film or episodes of one series, up to four seasons. Check duplicate cuts separately.",
                        Query=>"Enter a title, optionally followed by a year in parentheses, or use movie/123 or tv/123.",
                        Title=>"More information is needed to identify the title. Choose Find titles to compare results, then select the right ID.",
                        Order=>"The episode numbers need an order. Select a TV ID and choose Find episode orders, or correct the season and episode first.",
                        Identity=>"The provider references disagree with these files or map more than one release to the same episode. Check them individually.",
                        NotFound=>"TMDB could not find this ID, season or group. Check the title and episode order.",
                        Credentials=>"TMDB refused the server key. Check the key in Metadata settings before trying again.",
                        Throttled=>"TMDB is limiting requests. Wait before trying again.",
                        Unavailable=>"TMDB could not be reached or returned an unreadable result. Try again later.",
                        Timeout=>"TMDB took too long to respond. Try a smaller selection or try again later.",
                    }.into());
                    return;
                }
                if let LocalRevision::BrowseTmdb { query } = revision {
                    if *commit
                        || page.applied
                        || !self.tmdb_enabled()
                        || page.source
                            != self.page.as_ref().and_then(|p| p.source)
                        || !page.suggestions.is_empty()
                        || page.choices.len() > 20
                        || query != self.tmdb_title.trim()
                    {
                        self.notice=Some("Could not confirm these catalog results. Try again.".into());
                        return;
                    }
                    let orders = query.starts_with("tv/");
                    if page.choices.is_empty() {
                        self.notice=Some(if orders{
                            "No alternate order returned. For ordinary seasons, leave the group blank. You can also check the provider connection."
                        }else{
                            "No titles returned. Check the title, year or provider connection."
                        }.into());
                    }
                    self.choices = page.choices;
                    return;
                }
                let local = matches!(revision, LocalRevision::DetectScenes);
                let tmdb = matches!(revision, LocalRevision::CheckTmdb { .. });
                if (matches!(revision, LocalRevision::Lookup) || tmdb || local)
                    && !commit
                {
                    if local && page.source == Some(LookupSource::Analysing) {
                        self.notice=Some("Local analysis is busy. Keep this selection and choose Find openings and endings again to check the result.".into());
                        return;
                    }
                    let mut ids = BTreeSet::new();
                    if page.suggestions.is_empty() && tmdb {
                        self.notice=Some("No single TMDB match was verified. Check the connection, use a movie/ or tv/ ID and check the episode order. Select one film or episodes from a single series.".into());
                        return;
                    }
                    if page.suggestions.is_empty() {
                        self.notice=Some(if local {"No repeated opening or ending was confirmed. You can set markers on an individual episode."} else {"No verified match. Check the provider connection, identifiers and selected files."}.into());
                        return;
                    }
                    if page.source.is_none()
                        || (tmdb && !self.tmdb_enabled())
                        || page.source
                            != if local {
                                Some(LookupSource::Recurring)
                            } else {
                                self.page.as_ref().and_then(|p| p.source)
                            }
                        || (local
                            && page.suggestions.iter().any(|s| {
                                s.fields
                                    .scenes
                                    .as_ref()
                                    .is_none_or(Vec::is_empty)
                                    || s.fields
                                        != LocalCorrection {
                                            scenes: s.fields.scenes.clone(),
                                            ..Default::default()
                                        }
                            }))
                        || page.suggestions.iter().any(|p| {
                            !ids.insert(p.id)
                                || !targets.iter().any(|t| t.id == p.id)
                        })
                    {
                        self.notice=Some("The source or selection changed. Reload the files.".into());
                        return;
                    }
                    self.notice = Some(format!(
                        "{} suggestions. {} unchanged. Check the proposed values before applying.",
                        ids.len(),
                        targets.len() - ids.len()
                    ));
                    let action = ReviewLocal::Revise {
                        targets: targets
                            .iter()
                            .filter(|t| ids.contains(&t.id))
                            .cloned()
                            .collect(),
                        revision: LocalRevision::Matched(
                            page.suggestions.clone(),
                        ),
                        commit: false,
                    };
                    self.preview = Some((action, page));
                } else if !commit {
                    self.preview = Some((action, page));
                } else {
                    if let Some(current) = &mut self.page {
                        for changed in page.entries {
                            if let Some(entry) = current
                                .entries
                                .iter_mut()
                                .find(|r| r.target.id == changed.target.id)
                            {
                                *entry = changed;
                            }
                        }
                    }
                    self.tmdb_title.clear();
                    self.episode_group.clear();
                    if (self.awaiting || self.automatic || self.edited)
                        && let Some(current) = &mut self.page
                    {
                        current.entries.retain(|row| {
                            if self.automatic {
                                return row.verified_with_id.is_some()
                                    && !row.awaiting_review;
                            }
                            if self.edited {
                                return row.corrected
                                    && row.verified_with_id.is_none();
                            }
                            row.awaiting_review
                        });
                        self.selected.retain(|id| {
                            current
                                .entries
                                .iter()
                                .any(|row| row.target.id == *id)
                        });
                    }
                    self.fields.clear();
                    self.notice = Some(match revision{
                        LocalRevision::Publish=>"Published the reviewed releases.",
                        LocalRevision::Retag{keep:true}=>"Confirmed. Scan the library to recheck and use this recording.",
                        LocalRevision::Retag{keep:false}=>"Confirmation withdrawn.",
                        _=>"Corrections saved. Original media files are unchanged.",
                    }.into());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example(library: Uuid, id: Uuid) -> LocalReviewPage {
        LocalReviewPage {
            library,
            next: None,
            applied: false,
            source: None,
            suggestions: vec![],
            choices: vec![],
            tmdb_issue: None,
            automatic_filter: false,
            has_repairs: false,
            repairs: vec![],
            has_moves: false,
            moves: vec![],
            entries: vec![ReviewedLocal {
                target: ReviewVersion { id, revision: 1 },
                filename: "01.flac".into(),
                scanned: "Track 1".into(),
                current: "Track 1".into(),
                proposed: None,
                corrected: false,
                verified_with_id: None,
                progress_match: false,
                joined: false,
                awaiting_review: false,
                lookup_issue: None,
                undo: false,
                retain_audio: None,
                has_cover: false,
            }],
        }
    }

    #[test]
    fn catalog_audio_moves_confirm_only_a_live_choice() {
        use ferrex_api_types::api::types::catalog::{
            AudioMove, EarlierRecording, MovePreview,
        };
        let mut editor = Editor::default();
        let library = Uuid::from_u128(4);
        let id = Uuid::from_u128(7);
        let item = Uuid::from_u128(9);
        editor.open(library, Kind::Music);
        let mut page = example(library, id);
        page.has_moves = true;
        editor.hear(editor.serial, Ok(page.clone()));
        assert!(editor.show_moves());
        assert_eq!(editor.act(Action::Moves).len(), 1);
        page.entries.clear();
        let target = ReviewVersion { id, revision: 3 };
        page.moves.push(AudioMove {
            target: target.clone(),
            decision: None,
            preview: MovePreview {
                incoming: "New".into(),
                reason: MoveReason::Release,
                earlier: vec![EarlierRecording {
                    item,
                    label: "Old".into(),
                    selectable: true,
                }],
            },
        });
        editor.hear(editor.serial, Ok(page.clone()));
        assert!(editor.act(Action::AcceptMove(id)).is_empty());
        assert!(
            editor
                .act(Action::ChooseMove(
                    target.clone(),
                    MoveDecision::Retain(library)
                ))
                .is_empty()
        );
        assert!(editor.move_cards().next().unwrap().confirmation.is_none());
        let action = editor.move_cards().next().unwrap().choices[0]
            .1
            .clone()
            .unwrap();
        assert!(editor.act(action.clone()).is_empty());
        let (question, confirm) =
            editor.move_cards().next().unwrap().confirmation.unwrap();
        assert!(question.contains("Old") && question.contains("history"));
        editor.act(Action::Cancel);
        assert!(editor.act(confirm.clone()).is_empty());
        editor.act(action);
        let send = editor.act(confirm).remove(0);
        let wire: ReviewLocalRequest =
            serde_json::from_str(send.body.as_deref().unwrap()).unwrap();
        assert_eq!(
            wire.action,
            ReviewLocal::DecideMove {
                target,
                decision: MoveDecision::Retain(item)
            }
        );
        assert!(editor.act(Action::AcceptMove(id)).is_empty());
        page.moves[0].target.revision = 4;
        page.moves[0].decision = Some(MoveDecision::Retain(item));
        page.applied = true;
        editor.hear(editor.serial, Ok(page));
        assert!(editor.move_cards().next().unwrap().choices[0].2);
        assert!(editor.move_cards().next().unwrap().clear.is_some());
        editor.act(Action::Edited);
        assert!(!editor.moving);
        assert_eq!(editor.move_cards().count(), 0);
    }
    #[test]
    fn catalog_review_repairs_are_searchable_but_never_selectable() {
        use ferrex_api_types::api::types::catalog::{
            LocalRepair, RepairReason,
        };
        let mut editor = Editor::default();
        let library = Uuid::from_u128(1);
        let target = Uuid::from_u128(2);
        let mut page = example(library, target);
        editor.open(library, Kind::Anime);
        editor.hear(editor.serial, Ok(page.clone()));
        assert!(editor.act(Action::Repairs).is_empty());
        page.automatic_filter = true;
        page.has_repairs = true;
        editor.act(Action::Find);
        editor.hear(editor.serial, Ok(page.clone()));
        editor.act(Action::Select(target));
        assert_eq!(editor.count(), 1);
        let read = |request: Request| {
            serde_json::from_str::<ReviewLocalRequest>(
                request.body.as_deref().unwrap(),
            )
            .unwrap()
            .action
        };
        assert_eq!(
            read(editor.act(Action::Repairs).remove(0)),
            ReviewLocal::Repairs {
                query: String::new(),
                after: None
            }
        );
        assert!(editor.rows().is_empty());
        page.entries.clear();
        page.repairs.push(LocalRepair {
            filename: "set/02.mkv".into(),
            reason: RepairReason::Metadata,
        });
        page.next = Some(target);
        editor.hear(editor.serial, Ok(page.clone()));
        assert!(editor.repair_rows().next().unwrap().2.contains("NFO"));
        editor.act(Action::All);
        editor.act(Action::Select(target));
        assert_eq!(editor.count(), 0);
        assert!(editor.act(Action::Preview).is_empty());
        assert_eq!(
            read(editor.act(Action::Next).remove(0)),
            ReviewLocal::Repairs {
                query: String::new(),
                after: Some(target)
            }
        );
        editor.hear(editor.serial, Ok(page.clone()));
        editor.act(Action::Query("set".into()));
        assert_eq!(
            read(editor.act(Action::Find).remove(0)),
            ReviewLocal::Repairs {
                query: "set".into(),
                after: None
            }
        );
        editor.hear(editor.serial, Ok(page));
        editor.act(Action::Awaiting);
        assert!(editor.awaiting && !editor.repairing);
    }

    #[test]
    fn catalog_review_can_audit_the_origin_of_scan_decisions() {
        let mut editor = Editor::default();
        let library = Uuid::from_u128(1);
        let mut page = example(library, Uuid::from_u128(2));
        editor.open(library, Kind::Anime);
        editor.hear(editor.serial, Ok(page.clone()));
        assert!(editor.act(Action::Automatic).is_empty(), "older server");
        editor.act(Action::Awaiting);
        page.automatic_filter = true;
        editor.hear(editor.serial, Ok(page.clone()));
        editor.act(Action::Query("Harbor".into()));
        let read = |request: Request| {
            serde_json::from_str::<ReviewLocalRequest>(
                request.body.as_deref().unwrap(),
            )
            .unwrap()
            .action
        };
        assert_eq!(
            read(editor.act(Action::Automatic).remove(0)),
            ReviewLocal::Automatic {
                query: "Harbor".into(),
                after: None
            }
        );
        assert!(editor.automatic && !editor.awaiting && !editor.edited);
        let cursor = Some(page.entries[0].target.id);
        page.next = cursor;
        page.entries[0].verified_with_id = Some(false);
        editor.hear(editor.serial, Ok(page.clone()));
        assert_eq!(
            editor.automatic_label(&editor.rows()[0]),
            Some("Automatic · Exact title")
        );
        assert_eq!(
            read(editor.act(Action::Next).remove(0)),
            ReviewLocal::Automatic {
                query: "Harbor".into(),
                after: cursor
            }
        );
        page.entries[0].verified_with_id = Some(true);
        editor.hear(editor.serial, Ok(page.clone()));
        assert_eq!(
            editor.automatic_label(&editor.rows()[0]),
            Some("Automatic · TMDB ID")
        );
        editor.act(Action::All);
        editor.act(Action::Edit(Field::Title, "Correction".into()));
        assert_eq!(editor.act(Action::Preview).len(), 1);
        page.entries[0].proposed = Some("Correction".into());
        editor.hear(editor.serial, Ok(page.clone()));
        assert_eq!(editor.rows().len(), 1);
        assert_eq!(editor.act(Action::Apply).len(), 1);
        page.applied = true;
        page.entries[0].target.revision += 1;
        page.entries[0].corrected = true;
        page.entries[0].verified_with_id = None;
        editor.hear(editor.serial, Ok(page));
        assert!(editor.rows().is_empty());
        assert_eq!(editor.count(), 0);
        assert_eq!(
            read(editor.act(Action::Edited).remove(0)),
            ReviewLocal::Find {
                query: "Harbor".into(),
                after: None,
                edited: true
            }
        );
        assert!(!editor.automatic && editor.edited);
    }

    #[test]
    fn catalog_review_publishes_only_a_checked_release_selection() {
        let mut editor = Editor::default();
        let library = Uuid::from_u128(1);
        editor.open(library, Kind::Anime);
        let mut page = example(library, Uuid::from_u128(2));
        page.entries[0].awaiting_review = true;
        page.entries[0].lookup_issue =
            Some(ferrex_api_types::api::types::catalog::TmdbIssue::Order);
        assert_eq!(editor.hold(&page.entries[0]).unwrap().0, "Check order");
        editor.hear(editor.serial, Ok(page.clone()));
        editor.act(Action::Awaiting);
        editor.hear(editor.serial, Ok(page.clone()));
        editor.act(Action::All);
        assert_eq!(editor.preview_label(), "Preview publication");
        assert!(editor.act(Action::Apply).is_empty());
        assert_eq!(editor.act(Action::Preview).len(), 1);
        page.entries[0].proposed = Some("Publish · Episode".into());
        editor.hear(editor.serial, Ok(page.clone()));
        assert_eq!(editor.apply_label(), "Publish selection");
        let applied = editor.act(Action::Apply).remove(0);
        let parsed: ReviewLocalRequest =
            serde_json::from_str(applied.body.as_deref().unwrap()).unwrap();
        assert_eq!(
            parsed.action,
            ReviewLocal::Revise {
                targets: vec![page.entries[0].target.clone()],
                revision: LocalRevision::Publish,
                commit: true
            }
        );
        page.applied = true;
        page.entries[0].awaiting_review = false;
        assert!(editor.hold(&page.entries[0]).is_none());
        page.entries[0].target.revision += 1;
        editor.hear(editor.serial, Ok(page));
        assert!(editor.rows().is_empty());
        assert!(editor.act(Action::Apply).is_empty());
    }

    #[test]
    fn catalog_review_tmdb_finishes_the_proposal_without_a_second_request() {
        let mut editor = Editor::default();
        let library = Uuid::new_v4();
        let first = Uuid::new_v4();
        editor.open(library, Kind::Anime);
        let mut page = example(library, first);
        page.entries[0].awaiting_review = true;
        page.source = Some(LookupSource::ShokoAndTmdb);
        editor.hear(editor.serial, Ok(page.clone()));
        assert!(editor.tmdb_enabled());
        assert_eq!(editor.lookup(), Some("Check Shoko"));
        editor.act(Action::All);
        editor.act(Action::Query("Local video file".into()));
        assert!(editor.act(Action::CheckTmdb).is_empty());
        editor.act(Action::TmdbTitle("Harbor".into()));
        let mut pick = page.clone();
        pick.entries[0].proposed = Some("Unchanged".into());
        for group in [None, Some("abcdef012345abcdef012345".to_owned())] {
            assert_eq!(
                editor.browse_label(),
                if group.is_some() {
                    "Find episode orders"
                } else {
                    "Find titles"
                }
            );
            let body = editor.act(Action::BrowseTmdb).remove(0).body.unwrap();
            assert!(!body.contains("Local video file"));
            pick.choices =
                vec![ferrex_api_types::api::types::catalog::TmdbChoice {
                    label: "Harbor".into(),
                    query: "tv/41".into(),
                    group: group.clone(),
                }];
            editor.hear(editor.serial, Ok(pick.clone()));
            assert_eq!(editor.choices.len(), 1);
            assert!(editor.act(Action::UseTmdb(0)).is_empty());
            assert_eq!(editor.tmdb_title, "tv/41");
            assert_eq!(editor.episode_group, group.unwrap_or_default());
            assert!(editor.act(Action::Apply).is_empty());
        }
        editor.act(Action::TmdbTitle("tv/73".into()));
        assert!(editor.episode_group.is_empty());
        editor.act(Action::TmdbTitle("tv/41".into()));
        assert!(editor.act(Action::Preview).is_empty());
        editor.act(Action::EpisodeGroup("other".into()));
        assert!(editor.act(Action::CheckTmdb).is_empty());
        editor.act(Action::EpisodeGroup(String::new()));
        let _ = editor.act(Action::CheckTmdb).remove(0);
        pick.choices.clear();
        pick.tmdb_issue =
            Some(ferrex_api_types::api::types::catalog::TmdbIssue::Throttled);
        editor.hear(editor.serial, Ok(pick));
        assert!(
            editor
                .notice
                .as_deref()
                .unwrap()
                .contains("limiting requests")
        );
        assert!(editor.act(Action::Apply).is_empty());
        let preview = editor.act(Action::CheckTmdb).remove(0);
        let body = preview.body.unwrap();
        assert!(!body.contains("Local video file"));
        assert!(body.contains("tv/41"));
        page.entries[0].proposed = Some("Publish · Episode".into());
        page.suggestions.push(
            ferrex_api_types::api::types::catalog::SuggestedCorrection {
                id: first,
                fields: LocalCorrection {
                    series_key: Some("tmdb:41".into()),
                    ..Default::default()
                },
            },
        );
        editor.hear(editor.serial, Ok(page));
        assert_eq!(editor.apply_label(), "Publish selection");
        let request = editor.act(Action::Apply).remove(0);
        let parsed: ReviewLocalRequest =
            serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
        assert!(matches!(
            parsed.action,
            ReviewLocal::Revise {
                commit: true,
                revision: LocalRevision::Matched(_),
                ..
            }
        ));
    }

    #[test]
    fn catalog_review_only_commits_the_previewed_provider_matches() {
        let mut editor = Editor::default();
        let library = Uuid::from_u128(1);
        let first = Uuid::from_u128(2);
        let other = Uuid::from_u128(3);
        editor.open(library, Kind::Anime);
        let mut page = example(library, first);
        page.source = Some(LookupSource::Shoko);
        page.entries.extend(example(library, other).entries);
        editor.hear(editor.serial, Ok(page.clone()));
        assert_eq!(editor.lookup(), Some("Check Shoko"));
        editor.act(Action::All);
        assert_eq!(editor.act(Action::Lookup).len(), 1);
        page.entries[0].proposed = Some("Matched".into());
        page.entries[1].proposed = Some("Unchanged".into());
        page.suggestions.push(
            ferrex_api_types::api::types::catalog::SuggestedCorrection {
                id: first,
                fields: LocalCorrection {
                    title: Some("Matched".into()),
                    ..Default::default()
                },
            },
        );
        editor.hear(editor.serial, Ok(page.clone()));
        let applied = editor.act(Action::Apply).remove(0);
        let parsed: ReviewLocalRequest =
            serde_json::from_str(applied.body.as_deref().unwrap()).unwrap();
        let ReviewLocal::Revise {
            targets,
            revision: LocalRevision::Matched(matches),
            commit: true,
        } = parsed.action
        else {
            panic!("expected a frozen set of corrections")
        };
        assert_eq!(targets, vec![page.entries[0].target.clone()]);
        assert_eq!(matches, page.suggestions);
    }

    #[test]
    fn catalog_review_invalidates_preview_on_edit_and_on_switching_libraries() {
        let mut editor = Editor::default();
        let (lib, id) = (Uuid::from_u128(1), Uuid::from_u128(2));
        editor.open(lib, Kind::Music);
        editor.hear(editor.serial, Ok(example(lib, id)));
        editor.act(Action::Select(id));
        editor.act(Action::Edit(Field::Title, "New".into()));
        assert!(editor.act(Action::Apply).is_empty());
        let request = editor.act(Action::Preview).remove(0);
        let parsed: ReviewLocalRequest =
            serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
        assert!(matches!(
            parsed.action,
            ReviewLocal::Revise { commit: false, .. }
        ));
        let mut comparison = example(lib, id);
        comparison.entries[0].proposed = Some("New".into());
        editor.hear(editor.serial, Ok(comparison.clone()));
        assert!(editor.comparison().is_some());
        editor.act(Action::Edit(Field::Title, "Later".into()));
        assert!(editor.act(Action::Apply).is_empty());
        editor.act(Action::Preview);
        let serial = editor.serial;
        editor.close();
        editor.open(Uuid::from_u128(3), Kind::Anime);
        editor.hear(serial, Ok(comparison));
        assert!(
            editor.rows().is_empty()
                && editor.comparison().is_none()
                && editor.busy()
        );
    }
}

fn parse_markers(value: &str) -> Option<Vec<Marker>> {
    if value.trim().eq_ignore_ascii_case("none") {
        return Some(vec![]);
    }
    fn ms(text: &str) -> Option<u64> {
        let (minutes, seconds) = text.trim().split_once(':')?;
        let (whole, fraction) =
            seconds.split_once('.').unwrap_or((seconds, ""));
        if fraction.len() > 3 || !fraction.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let seconds: u64 = whole.parse().ok()?;
        let minutes: u64 = minutes.parse().ok()?;
        if seconds >= 60 || minutes > 1440 {
            return None;
        }
        Some(
            minutes * 60_000
                + seconds * 1000
                + format!("{fraction:0<3}").parse::<u64>().ok()?,
        )
    }
    let mut markers = vec![];
    for row in value.split(',') {
        let (code, span) = row.trim().split_once(' ')?;
        let kind = match code.to_ascii_lowercase().as_str() {
            "op" | "opening" => MarkerKind::Opening,
            "ed" | "ending" => MarkerKind::Ending,
            "preview" => MarkerKind::Preview,
            "recap" => MarkerKind::Recap,
            "post" | "post-credits" => MarkerKind::PostCredits,
            _ => return None,
        };
        let (a, b) = span.split_once(['-', '–'])?;
        let (start_ms, end_ms) = (ms(a)?, ms(b)?);
        if markers.len() >= 24
            || start_ms >= end_ms
            || end_ms - start_ms > 600_000
            || markers.last().is_some_and(|m: &Marker| m.end_ms > start_ms)
        {
            return None;
        }
        markers.push(Marker {
            kind,
            start_ms,
            end_ms,
        });
    }
    Some(markers)
}

#[test]
fn catalog_local_markers_use_the_clock_of_one_cut() {
    let markers =
        parse_markers("OP 0:20.1-1:50, ED 20:00–21:30, post 21:31.01-22:00")
            .unwrap();
    assert_eq!(markers[0].start_ms, 20_100);
    assert_eq!(markers[2].start_ms, 1_291_010);
    assert_eq!(parse_markers("None"), Some(vec![]));
    for bad in [
        "",
        "OP 0:20-0:60",
        "OP 1:00-1:00",
        "ED 1:00-2:00, post 1:55-2:05",
        "OP 2:10.1234-2:30",
    ] {
        assert!(parse_markers(bad).is_none());
    }
}
