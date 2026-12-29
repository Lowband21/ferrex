//! Shared web and desktop Review editor for a verified local library.
//! Each preview is tied to the exact fields and item revisions it compared.
use super::{About, Ask, Method, Request, Trouble};
use crate::libraries::Kind;
use ferrex_api_types::api::types::catalog::{
    LocalCorrection, LocalReviewPage, LocalRevision, LookupSource, Marker,
    MarkerKind, ReviewLocal, ReviewLocalRequest, ReviewedLocal,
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
    Find,
    Edited,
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
    /// Limit to files with overrides.
    pub edited: bool,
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
        self.page.as_ref().map_or(&[], |p| p.entries.as_slice())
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
    /// Provider labels are only offered for the configured library.
    pub fn lookup(&self) -> Option<&'static str> {
        match self.page.as_ref()?.source? {
            LookupSource::MusicBrainz if self.music => {
                Some("Check MusicBrainz")
            }
            LookupSource::Shoko if !self.music => Some("Check Shoko"),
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
        if !matches!(action, Action::Apply) {
            self.preview = None;
        }
        let operation = match action {
            Action::Cancel => return vec![],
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
            Action::Find | Action::Next | Action::Edited => {
                let after = if matches!(action, Action::Next) {
                    let Some(next) = self.page.as_ref().and_then(|p| p.next)
                    else {
                        return vec![];
                    };
                    Some(next)
                } else {
                    None
                };
                if matches!(action, Action::Edited) {
                    self.edited = !self.edited;
                }
                self.selected.clear();
                self.fields.clear();
                ReviewLocal::Find {
                    query: self.query.clone(),
                    after,
                    edited: self.edited,
                }
            }
            Action::Preview
            | Action::Lookup
            | Action::DetectScenes
            | Action::Retag
            | Action::Undo
            | Action::Reset => {
                if self.selected.is_empty() {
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
                } else if matches!(action, Action::Lookup)
                    && self.lookup().is_some()
                {
                    LocalRevision::Lookup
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
            ReviewLocal::Find { .. } => {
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
                let local = matches!(revision, LocalRevision::DetectScenes);
                if (matches!(revision, LocalRevision::Lookup) || local)
                    && !commit
                {
                    if local && page.source == Some(LookupSource::Analysing) {
                        self.notice=Some("Local analysis is busy. Keep this selection and choose Find openings and endings again to check the result.".into());
                        return;
                    }
                    let mut ids = BTreeSet::new();
                    if page.suggestions.is_empty() {
                        self.notice=Some(if local {"No repeated opening or ending was confirmed. You can set markers on an individual episode."} else {"No verified match. Check the provider connection, identifiers and selected files."}.into());
                        return;
                    }
                    if page.source.is_none()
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
                    self.fields.clear();
                    self.notice = Some(match revision{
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
    use ferrex_api_types::api::types::catalog::ReviewVersion;

    fn example(library: Uuid, id: Uuid) -> LocalReviewPage {
        LocalReviewPage {
            library,
            next: None,
            applied: false,
            source: None,
            suggestions: vec![],
            entries: vec![ReviewedLocal {
                target: ReviewVersion { id, revision: 1 },
                filename: "01.flac".into(),
                scanned: "Track 1".into(),
                current: "Track 1".into(),
                proposed: None,
                corrected: false,
                undo: false,
                retain_audio: None,
                has_cover: false,
            }],
        }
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
