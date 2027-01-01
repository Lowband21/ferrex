//! Bounded totals and a checked place in a series or album. This is a navigation
//! hint. Playback always obtains a fresh, authorized plan for the file.
use super::*;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CatalogOverview {
    /// Same-library navigation targets drawn from placements, including
    /// the exact release when more than one album has the same name.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parents: Vec<Summary>,
    /// Coarse album state only. Provider failures and evidence stay in Review.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub match_status: Option<String>,
    pub tracks: u32,
    pub albums: u32,
    pub discs: u32,
    pub duration_ms: Option<u64>,
    pub seasons: u32,
    pub episodes: u32,
    pub films: u32,
    pub watched: u32,
    pub following: Option<CatalogEpisode>,
    /// A personal starting point in the album order. Older servers omit it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listening: Option<CatalogAlbumResume>,
    /// The exact track or episode in a single album or season. Fetch
    /// surrounding titles through the same viewer-scoped Children request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub siblings: Option<CatalogSiblingWindow>,
    /// Unique series occurrence of the current episode in the selected order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode_order: Option<CatalogEpisodeOrder>,
}

/// A direct episode start may continue only from a unique occurrence
/// in the viewer's selected series order. This grants no media access.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEpisodeOrder {
    pub parent: ItemId,
    pub revision: i64,
    pub position: u32,
    pub scheme: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogSiblingWindow {
    pub parent: ItemId,
    pub revision: i64,
    pub position: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogAlbumResume {
    pub revision: i64,
    pub position: u32,
    pub item: ItemId,
    pub title: Option<String>,
    /// A partial recording keeps its clock. A new track starts at zero.
    pub position_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEpisode {
    /// Snapshot of the library's order, not the parent's last edit.
    pub revision: i64,
    pub scheme: String,
    pub position: u32,
    pub item: ItemId,
    /// Display name for the actual target, omitted for spoiler protection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Resume the actual file if it differs from the currently preferred cut.
    pub resume_cut: Option<ItemId>,
    pub season_item: Option<ItemId>,
    pub season: Option<u32>,
    pub episode: Option<String>,
    pub position_ms: Option<u64>,
    pub gap: bool,
    #[serde(default)]
    pub film: bool,
}

impl CatalogOverview {
    pub fn valid_for(&self, summary: &Summary, schemes: &[String]) -> bool {
        self.parents.len() <= 16
            && self.parents.iter().enumerate().all(|(n, p)| {
                p.target.library == summary.target.library
                    && p.target.item != summary.target.item
                    && !p.target.item.0.is_nil()
                    && p.available
                    && p.revision >= 0
                    && !p.title.trim().is_empty()
                    && p.cover_revision.is_none_or(|r| r > 0)
                    && p.byline.is_none()
                    && p.gap_from.is_none()
                    && !self.parents[..n]
                        .iter()
                        .any(|other| other.target == p.target)
                    && matches!(
                        (summary.kind.as_str(), p.kind.as_str()),
                        ("music.recording", "music.release" | "music.artist")
                            | ("music.release", "music.artist")
                            | ("tv.season", "tv.series")
                            | (
                                "tv.episode",
                                "tv.series" | "tv.season" | "tv.franchise"
                            )
                            | ("film.movie", "tv.series" | "tv.franchise")
                    )
            })
            && self.watched <= self.episodes.saturating_add(self.films)
            && self.duration_ms != Some(0)
            && self.episode_order.as_ref().is_none_or(|place| {
                let mut series =
                    self.parents.iter().filter(|p| p.kind == "tv.series");
                summary.kind == "tv.episode"
                    && place.revision >= 0
                    && i32::try_from(place.position).is_ok()
                    && matches!(
                        place.scheme.as_str(),
                        "story"
                            | "episode"
                            | "absolute"
                            | "broadcast"
                            | "disc"
                            | "release"
                            | "chronological"
                    )
                    && series
                        .next()
                        .is_some_and(|p| p.target.item == place.parent)
                    && series.next().is_none()
            })
            && self.siblings.is_none_or(|place| {
                let kind = match summary.kind.as_str() {
                    "tv.episode" => "tv.season",
                    "music.recording" => "music.release",
                    _ => return false,
                };
                let mut parents =
                    self.parents.iter().filter(|p| p.kind == kind);
                place.revision >= 0
                    && i32::try_from(place.position).is_ok()
                    && parents
                        .next()
                        .is_some_and(|p| p.target.item == place.parent)
                    && parents.next().is_none()
            })
            && self.listening.as_ref().is_none_or(|track| {
                summary.kind == "music.release"
                    && self.tracks > 0
                    && schemes.iter().any(|s| s == "album")
                    && track.revision >= 0
                    && i32::try_from(track.position).is_ok()
                    && !track.item.0.is_nil()
                    && track.item != summary.target.item
                    && track.position_ms != Some(0)
                    && track.title.as_deref().is_none_or(|s| {
                        !s.trim().is_empty()
                            && s.len() <= 192
                            && !s.chars().any(char::is_control)
                    })
            })
            && self.following.as_ref().is_none_or(|next| {
                matches!(
                    summary.kind.as_str(),
                    "tv.series" | "tv.season" | "tv.franchise"
                ) && schemes.contains(&next.scheme)
                    && matches!(
                        next.scheme.as_str(),
                        "story"
                            | "episode"
                            | "absolute"
                            | "broadcast"
                            | "disc"
                            | "release"
                            | "chronological"
                    )
                    && next.revision >= 0
                    && i32::try_from(next.position).is_ok()
                    && !next.item.0.is_nil()
                    && next.item != summary.target.item
                    && next.title.as_deref().is_none_or(|s| {
                        s.len() <= 192
                            && !s.trim().is_empty()
                            && !s.chars().any(char::is_control)
                    })
                    && next.season_item.is_none_or(|i| !i.0.is_nil())
                    && next.position_ms != Some(0)
                    && next.resume_cut.is_none_or(|i| {
                        !i.0.is_nil()
                            && i != next.item
                            && i != summary.target.item
                            && next.position_ms.is_some()
                    })
                    && next
                        .episode
                        .as_deref()
                        .is_none_or(CatalogCard::episode_number)
            })
    }
}
