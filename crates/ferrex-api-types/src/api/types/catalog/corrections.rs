//! Review a bounded set of local matches. Overlays contain no filesystem
//! paths and do not change the stored playback or inventory identifiers.
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LocalCorrection {
    pub title: Option<String>,
    /// Use a catalog overview only where this release has no local plot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub synopsis: Option<String>,
    pub collection: Option<String>,
    /// The wider story. An empty value detaches this work from it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub franchise: Option<String>,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub number: Option<String>,
    pub volume: Option<u16>,
    pub absolute: Option<String>,
    pub story: Option<u32>,
    pub disc_order: Option<u32>,
    pub broadcast: Option<u32>,
    pub chronological: Option<u32>,
    pub released: Option<chrono::NaiveDate>,
    pub optional: Option<bool>,
    pub film: Option<bool>,
    pub alias: Option<String>,
    pub recording: Option<String>,
    pub linked_timing: Option<bool>,
    pub prefer_cover: Option<bool>,
    pub series_key: Option<String>,
    pub episode_key: Option<String>,
    pub cut: Option<String>,
    pub timeline: Option<String>,
    pub preferred_cut: Option<bool>,
    pub release: Option<ReleaseCredits>,
    /// An editor-approved list of cut-relative intervals. None preserves
    /// local chapters. An explicit empty list turns off every skip.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scenes: Option<Vec<Marker>>,
}

impl LocalCorrection {
    pub fn merge(&mut self, other: &Self) {
        macro_rules! replace {
            ($($key:ident),*) => {
                $(if other.$key.is_some() { self.$key.clone_from(&other.$key); })*
            };
        }
        replace!(
            title,
            synopsis,
            collection,
            franchise,
            artist,
            album_artist,
            number,
            volume,
            absolute,
            story,
            disc_order,
            broadcast,
            chronological,
            released,
            optional,
            film,
            alias,
            recording,
            linked_timing,
            prefer_cover,
            series_key,
            episode_key,
            cut,
            timeline,
            preferred_cut,
            scenes,
            release
        );
        if other.release.is_none()
            && (other.collection.is_some()
                || other.artist.is_some()
                || other.album_artist.is_some()
                || other.number.is_some()
                || other.volume.is_some())
        {
            self.release = None;
        }
    }

    pub fn valid(&self, family: LibraryFamily) -> bool {
        if let Some(text) = &self.synopsis
            && (family != LibraryFamily::MixedVideo
                || text.len() > 2048
                || text.trim().is_empty()
                || text.chars().any(char::is_control))
        {
            return false;
        }
        if [
            &self.title,
            &self.collection,
            &self.artist,
            &self.album_artist,
            &self.alias,
            &self.recording,
            &self.series_key,
            &self.episode_key,
            &self.cut,
            &self.timeline,
        ]
        .into_iter()
        .flatten()
        .any(|v| {
            v.trim().is_empty()
                || v.len() > 384
                || v.chars().any(char::is_control)
        }) {
            return false;
        }
        if self
            .franchise
            .as_ref()
            .is_some_and(|v| v.len() > 256 || v.chars().any(char::is_control))
        {
            return false;
        }
        match family {
            LibraryFamily::MixedVideo => {
                self.scenes.as_deref().is_none_or(|entries| {
                    entries.len() <= 24
                        && entries
                            .windows(2)
                            .all(|ab| ab[0].end_ms <= ab[1].start_ms)
                        && entries.iter().all(|m| {
                            m.start_ms < m.end_ms
                                && m.end_ms - m.start_ms <= 600_000
                        })
                }) && self.artist.is_none()
                    && self.album_artist.is_none()
                    && self.recording.is_none()
                    && self.linked_timing.is_none()
                    && self.release.is_none()
                    && [&self.number, &self.absolute].into_iter().flatten().all(
                        |value| {
                            value.len() <= 24
                                && value
                                    .split(['.', '-'])
                                    .all(|part| part.parse::<u32>().is_ok())
                        },
                    )
            }
            LibraryFamily::Music => {
                self.scenes.is_none()
                    && self.absolute.is_none()
                    && self.franchise.is_none()
                    && self.series_key.is_none()
                    && self.episode_key.is_none()
                    && self.timeline.is_none()
                    && self.cut.is_none()
                    && self.preferred_cut.is_none()
                    && self.release.as_ref().is_none_or(ReleaseCredits::valid)
                    && self.story.is_none()
                    && self.disc_order.is_none()
                    && self.chronological.is_none()
                    && self.broadcast.is_none()
                    && self.released.is_none()
                    && self.optional.is_none()
                    && self.film.is_none()
                    && self.alias.is_none()
                    && self.volume != Some(0)
                    && self
                        .number
                        .as_ref()
                        .is_none_or(|s| s.parse::<u16>().is_ok_and(|n| n > 0))
            }
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewVersion {
    pub id: Uuid,
    pub revision: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalRevision {
    /// Publish the selected local releases with their reviewed, scanned fields.
    Publish,
    Change(Box<LocalCorrection>),
    /// Server-side lookup requested by an administrator. Preview only.
    Lookup,
    /// Look up the supplied catalog title or numeric ID. A group is an
    /// explicit alternate episode order for this show.
    CheckTmdb {
        query: String,
        group: Option<String>,
    },
    /// A human can disambiguate a title or choose a show's episode group
    /// before previewing any assignments.
    BrowseTmdb {
        query: String,
    },
    /// Request a bounded local comparison of episode starts and ends.
    DetectScenes,
    /// One independently reviewed match per file. Never trigger a second
    /// provider request on commit.
    Matched(Vec<SuggestedCorrection>),
    /// Keep the same recording and history on the next scan of this exact file.
    Retag {
        keep: bool,
    },
    Undo,
    Reset,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReviewLocal {
    /// Unpublished releases, with the same bounded search and pagination.
    Awaiting { query: String, after: Option<Uuid> },
    Find {
        query: String,
        after: Option<Uuid>,
        edited: bool,
    },
    Revise {
        targets: Vec<ReviewVersion>,
        revision: LocalRevision,
        commit: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewLocalRequest {
    pub library: Uuid,
    pub action: ReviewLocal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewedLocal {
    pub target: ReviewVersion,
    pub filename: String,
    pub scanned: String,
    pub current: String,
    pub proposed: Option<String>,
    pub corrected: bool,
    /// The proposed assignment has not been published. The prior one, if any, stays in place.
    #[serde(default)]
    pub awaiting_review: bool,
    pub undo: bool,
    pub has_cover: bool,
    /// A proposed replacement, and whether a reviewer already confirmed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retain_audio: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalReviewPage {
    pub library: Uuid,
    pub entries: Vec<ReviewedLocal>,
    pub next: Option<Uuid>,
    pub applied: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<LookupSource>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggestions: Vec<SuggestedCorrection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<TmdbChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmdb_issue: Option<TmdbIssue>,
}

/// Sanitized outcomes only. An upstream error can contain credentials,
/// provider URLs, titles or other information the client should not log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TmdbIssue {
    Selection,
    Query,
    Title,
    Order,
    Identity,
    NotFound,
    Credentials,
    Throttled,
    Unavailable,
    Timeout,
}

/// One selectable catalog reference. Choosing it fills the editor. Only a
/// subsequent check can propose a correction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TmdbChoice {
    pub label: String,
    /// A namespaced movie or TV identifier.
    pub query: String,
    pub group: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LookupSource {
    Analysing,
    Recurring,
    Shoko,
    Tmdb,
    ShokoAndTmdb,
    MusicBrainz,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuggestedCorrection {
    pub id: Uuid,
    pub fields: LocalCorrection,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseCredits {
    pub release: Uuid,
    pub group: Option<Uuid>,
    pub recording: Uuid,
    pub track: Uuid,
    pub artists: Vec<(Uuid, String)>,
    pub album_artists: Vec<(Uuid, String)>,
    pub year: Option<u16>,
    pub country: Option<String>,
    pub catalog_number: Option<String>,
}

impl ReleaseCredits {
    fn valid(&self) -> bool {
        let text = |s: &str| {
            !s.trim().is_empty()
                && s.len() <= 256
                && !s.chars().any(char::is_control)
        };
        !self.release.is_nil()
            && !self.recording.is_nil()
            && !self.track.is_nil()
            && self.group.is_none_or(|id| !id.is_nil())
            && self.year.is_none_or(|y| (1..=9999).contains(&y))
            && self
                .country
                .iter()
                .chain(&self.catalog_number)
                .all(|s| text(s))
            && [&self.artists, &self.album_artists]
                .into_iter()
                .all(|credits| {
                    (1..=32).contains(&credits.len())
                        && credits
                            .iter()
                            .all(|(id, name)| !id.is_nil() && text(name))
                })
    }
}
