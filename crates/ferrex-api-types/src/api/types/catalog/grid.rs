//! Random access is separate from cursor paging. A jump names the same
//! library and any pinned clocks, or starts a new snapshot at any offset.
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogGridQuery {
    pub view: String,
    pub query: String,
    pub sort: String,
    pub descending: bool,
    pub activity: Option<String>,
    pub filters: Vec<(String, String)>,
    pub offset: u32,
    pub limit: u16,
    pub revision: Option<i64>,
    pub viewer_revision: Option<i64>,
}

fn text(value: &str, max: usize) -> bool {
    value.len() <= max && !value.chars().any(char::is_control)
}

impl CatalogGridQuery {
    /// Personal changes may move rows only for these sorts and filters.
    pub fn personal_order(&self) -> bool {
        self.activity.is_some()
            || matches!(self.sort.as_str(), "plays" | "last_play" | "rating")
    }

    pub fn valid_for(&self, family: LibraryFamily) -> bool {
        let anime = match family {
            LibraryFamily::Music => false,
            LibraryFamily::MixedVideo => true,
            _ => return false,
        };
        let category = match self.view.as_str() {
            "all" | "library" => true,
            "albums" | "artists" | "genres" | "folders" | "songs"
            | "videos" => !anime,
            "series" | "franchises" | "films" | "episodes" => anime,
            _ => false,
        };
        let sorting = match self.sort.as_str() {
            "title" | "added" | "year" | "duration" | "plays" | "last_play"
            | "rating" => true,
            "artist" | "album" => !anime,
            _ => false,
        };
        let activity = match self.activity.as_deref() {
            None | Some("favorites" | "rated" | "recent" | "top") => true,
            Some("unplayed" | "resume") => !matches!(
                self.view.as_str(),
                "genres" | "folders" | "artists" | "franchises"
            ),
            _ => false,
        };
        category
            && sorting
            && activity
            && text(&self.query, 256)
            && (1..=PAGE_LIMIT).contains(&self.limit)
            && match (self.revision, self.viewer_revision) {
                (None, None) => true,
                (Some(r), None) => r >= 0 && !self.personal_order(),
                (Some(r), Some(v)) => r >= 0 && v >= 0,
                _ => false,
            }
            && self.filters.len() <= 8
            && self.filters.iter().enumerate().all(|(i, (axis, label))| {
                if self.filters[..i].iter().any(|(a, _)| a == axis) {
                    return false;
                }
                if axis == "artwork" {
                    // An episode image can be masked by the viewer's spoiler
                    // preference. Never disclose its existence through a count.
                    return (!anime
                        || matches!(self.view.as_str(), "films" | "series"))
                        && matches!(label.as_str(), "missing" | "present");
                }
                (axis == "genres" || CatalogFilter::topic_axis(axis, anime))
                    && !label.trim().is_empty()
                    && text(label, 256)
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GridRequest {
    pub library: LibraryId,
    pub query: CatalogGridQuery,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogCard {
    /// Optional landscape art for an episode row. Its owner is the paired title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub still: Option<ArtworkInfo>,
    pub year: Option<i32>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub track: Option<u32>,
    pub disc: Option<u32>,
    pub video: bool,
    pub duration_ms: Option<u64>,
    pub series: Option<String>,
    pub episode: Option<String>,
    pub season: Option<u32>,
    pub synopsis: Option<String>,
    pub genres: Vec<String>,
    pub quality: Option<String>,
    pub plays: u64,
    pub position_ms: Option<u64>,
    pub finished: bool,
    pub favorite: bool,
    pub rating: u8,
}

impl CatalogCard {
    pub fn valid(&self) -> bool {
        let label = |s: &str, max| !s.trim().is_empty() && text(s, max);
        self.rating <= 5
            && self.still.as_ref().is_none_or(|s| {
                s.slot == ArtSlot::Thumbnail
                    && s.revision > 0
                    && s.width > 0
                    && s.height > 0
            })
            && self.genres.len() <= 6
            && self.genres.iter().all(|s| label(s, 96))
            && self.episode.as_deref().is_none_or(Self::episode_number)
            && self.synopsis.as_deref().is_none_or(|s| label(s, 512))
            && [&self.artist, &self.album, &self.series, &self.quality]
                .into_iter()
                .flatten()
                .all(|s| label(s, 192))
    }

    /// Some episode labels contain entire titles. Only pass numbering.
    pub fn episode_number(tag: &str) -> bool {
        tag.len() <= 24
            && tag.bytes().any(|c| c.is_ascii_digit())
            && tag
                .bytes()
                .all(|c| c.is_ascii_digit() || matches!(c, b'.' | b'-' | b'+'))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogGrid {
    pub offset: u32,
    pub total: u32,
    pub viewer_revision: Option<i64>,
    pub cards: Vec<CatalogCard>,
    /// Consecutive labels and their counts, in the authorized order. Only
    /// the first window carries the optional hints for the desktop picker.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<(String, u32)>,
}

impl CatalogGrid {
    /// A partial hint would point into the wrong window. Older servers
    /// supply no groups and retain the ordinary scroll bar.
    pub fn valid_groups(&self) -> bool {
        self.groups.is_empty()
            || self.offset == 0
                && self.groups.len() <= 1024
                && self.groups.iter().all(|(name, n)| {
                    *n != 0 && !name.trim().is_empty() && text(name, 32)
                })
                && self
                    .groups
                    .iter()
                    .try_fold(0u32, |sum, (_, n)| sum.checked_add(*n))
                    == Some(self.total)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridPage {
    pub library: LibraryId,
    pub revision: i64,
    pub entries: Vec<Summary>,
    pub grid: CatalogGrid,
}
