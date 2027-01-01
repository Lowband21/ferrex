//! A bounded, library-qualified catalog contract. Schema support is explicit
//! and independent of application versions or which decoders are installed.

pub use ferrex_model::{
    LibraryId,
    catalog::{
        AssetId, Bookmark, CatalogLibrary, Content, EditionId, Extent, ItemId,
        ItemKind, ItemRef, LibraryFamily, Locator, Manifest, Outputs, Part,
        PartId, Placement, PlacementId, Presentation, RenditionId,
        ResolvedPosition,
    },
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

mod grid;
pub use grid::*;
mod video_selection;
pub use ferrex_model::MediaID as CollectionVideoId;
pub use video_selection::*;
/// Accept only native collection kinds, never synthetic provider identities.
pub fn collection_video_id(kind: &str, id: Uuid) -> Option<CollectionVideoId> {
    use ferrex_model::{EpisodeID, MediaID, MovieID, SeasonID, SeriesID};
    if id.is_nil() {
        return None;
    }
    Some(match kind {
        "movie" | "film.movie" => MediaID::Movie(MovieID(id)),
        "series" | "tv.series" => MediaID::Series(SeriesID(id)),
        "season" | "tv.season" => MediaID::Season(SeasonID(id)),
        "episode" | "tv.episode" => MediaID::Episode(EpisodeID(id)),
        _ => return None,
    })
}
mod corrections;
pub mod music_review;
pub use corrections::*;
mod progress_links;
pub use progress_links::*;
mod discovery;
pub use discovery::*;
mod queues;
pub use queues::*;
mod working_order;
pub use working_order::*;
mod scrobble;
pub use scrobble::*;
mod exchange;
pub use exchange::*;
mod playlists;
pub use playlists::*;
mod offline;
pub use offline::*;
mod covers;
pub use covers::*;
mod overview;
pub use overview::*;
mod notes;
pub use notes::*;

/// The account's play order on this copy of an ordinary series.
/// Sent with the file ticket. These IDs never grant access to another
/// episode and never replace the canonical coordinates in watch history.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpisodeSequence {
    /// Validated against the exact file named by the current ticket.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<Marker>,
    /// Preferred audio and subtitle languages, resolved against each file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialogue: Option<String>,
    pub episodes: Vec<Uuid>,
    /// Manual Next can cross a gap. Automatic advancement should wait.
    pub stop_after: Vec<Uuid>,
}

/// Required on every catalog operation, including resource requests.
pub const VERSION_HEADER: &str = "x-ferrex-catalog-version";
pub const VERSION: &str = "1";
pub const PAGE_LIMIT: u16 = 50;
pub const MAX_PAGE_BYTES: usize = 256 * 1024;
pub const MAX_PARTS: usize = 1024;
pub const MAX_RENDITIONS: usize = 32;

/// A catalog title has no filesystem address. Retain unfamiliar kind codes so
/// a new category can be shown without claiming a supported action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(
    feature = "rkyv",
    derive(rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)
)]
pub struct Summary {
    pub target: ItemRef,
    pub kind: String,
    pub title: String,
    pub revision: i64,
    pub available: bool,
    pub cover_revision: Option<i64>,
    /// Compact display context for a song or release, scoped to this library.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byline: Option<String>,
    /// Previous episode when two neighboring regular-season files have
    /// a numbering gap. Never a link to another library.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap_from: Option<ItemId>,
}

impl Summary {
    pub fn known_kind(&self) -> Option<ItemKind> {
        ItemKind::from_code(&self.kind)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    pub library: LibraryId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewer_revision: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<CatalogFilter>,
    pub revision: i64,
    pub after: ItemId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageRequest {
    pub library: LibraryId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<CatalogFilter>,
    pub limit: u16,
    pub cursor: Option<Cursor>,
}

/// A query belongs to one authorized library and a stable snapshot.
/// Keep the original unfiltered request compatible with older clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogFilter {
    pub view: String,
    pub query: String,
}

impl CatalogFilter {
    /// Named filters return existing titles and a short list of matches.
    /// Music genres have their own ordered children in the catalog.
    pub fn is_topic(&self, anime: bool) -> bool {
        Self::topic_axis(&self.view, anime)
    }

    fn topic_axis(axis: &str, anime: bool) -> bool {
        match axis {
            "genres" | "studios" | "cast" | "staff" | "languages"
            | "subtitles" | "premieres" | "formats" => anime,
            "composers" | "conductors" | "performers" | "works" | "labels"
            | "codecs" => !anime,
            "years" => true,
            _ => false,
        }
    }

    pub fn valid(&self) -> bool {
        if self.view == "radio" {
            return self
                .query
                .parse::<uuid::Uuid>()
                .is_ok_and(|id| !id.is_nil());
        }
        self.query.len() <= 256
            && !self.query.chars().any(char::is_control)
            && (self.is_topic(true)
                || self.is_topic(false)
                || matches!(
                    self.view.as_str(),
                    "all"
                        | "library"
                        | "albums"
                        | "artists"
                        | "genres"
                        | "folders"
                        | "songs"
                        | "videos"
                        | "series"
                        | "franchises"
                        | "films"
                        | "episodes"
                        | "favorites"
                        | "recent"
                        | "unplayed"
                        | "top"
                        | "rated"
                        | "resume"
                ))
    }
}

impl PageRequest {
    pub fn valid(&self) -> bool {
        !self.library.0.is_nil()
            && self.filter.as_ref().is_none_or(CatalogFilter::valid)
            && (1..=PAGE_LIMIT).contains(&self.limit)
            && self.cursor.as_ref().is_none_or(|cursor| {
                cursor.library == self.library
                    && cursor.filter == self.filter
                    && cursor.revision >= 0
                    && !cursor.after.0.is_nil()
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page {
    pub library: LibraryId,
    pub revision: i64,
    pub entries: Vec<Summary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terms: Vec<String>,
    pub next: Option<Cursor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenRequest {
    pub target: ItemRef,
    pub edition: Option<EditionId>,
    pub rendition: Option<RenditionId>,
    pub presentation: Presentation,
    pub outputs: Outputs,
}

/// Film and TV use the existing playback ticket and viewing ledger. Generic
/// resources require a current grant on every GET, including range retries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    FilmTicket,
    CatalogResource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenPlan {
    pub manifest: Manifest,
    /// Generic resources require the lease plus current account authentication.
    pub lease: Option<Lease>,
    pub presentation: Presentation,
    pub delivery: Delivery,
    /// Always return the stored position, even if it belongs to a prior
    /// revision. Call Manifest::resolve before allowing a resume.
    pub position: Option<SavedPosition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPosition {
    pub revision: i64,
    pub bookmark: Bookmark,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavePosition {
    pub operation_id: Uuid,
    /// For playback this starts at the revision in the open plan, then
    /// follows receipts for that same lease. A save without a lease uses
    /// the item's edition revision, with zero for a new position.
    pub expected_revision: i64,
    pub rendition: RenditionId,
    pub bookmark: Bookmark,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PositionReceipt {
    pub operation_id: Uuid,
    /// Use only for the next write on this same playback or save sequence.
    /// A new player reads the edition bookmark again.
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceRequest {
    pub lease_id: Uuid,
    pub target: ItemRef,
    pub edition: EditionId,
    pub rendition: RenditionId,
    pub part: PartId,
    pub manifest_revision: i64,
    pub asset_revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangesRequest {
    pub library: LibraryId,
    pub after: i64,
    pub limit: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub target: ItemRef,
    pub revision: i64,
    pub removed: bool,
}

/// Changes invalidate only their subjects. The client advances to `through`
/// after applying the full page. A reset requires a new browse snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Changes {
    pub library: LibraryId,
    /// An unchanged catalog can still have new personal activity.
    /// Omitted by older servers and when the library itself changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewer_revision: Option<i64>,
    pub head: i64,
    pub through: i64,
    pub reset: bool,
    pub entries: Vec<Change>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderCursor {
    pub parent: ItemRef,
    pub scheme: String,
    pub revision: i64,
    pub after: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChildrenRequest {
    pub parent: ItemRef,
    pub scheme: String,
    pub cursor: Option<OrderCursor>,
    pub limit: u16,
}

impl ChildrenRequest {
    pub fn valid(&self) -> bool {
        !self.parent.library.0.is_nil()
            && !self.parent.item.0.is_nil()
            && (1..=PAGE_LIMIT).contains(&self.limit)
            && !self.scheme.trim().is_empty()
            && self.scheme.len() <= 128
            && self.cursor.as_ref().is_none_or(|c| {
                c.parent == self.parent
                    && c.scheme == self.scheme
                    && c.revision >= 0
                    && i32::try_from(c.after).is_ok()
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Children {
    pub parent: ItemRef,
    pub revision: i64,
    pub entries: Vec<Placement>,
    /// One title per occurrence, in the same authorized snapshot. Earlier
    /// rehearsals returned placements alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub titles: Vec<Summary>,
    /// Compact metadata for the same occurrences, including repeats.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<CatalogCard>,
    pub next: Option<OrderCursor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lease {
    pub id: Uuid,
    /// The server can join two separately authorized, aligned Music leases.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub linked_listening: bool,
    pub expires_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtSlot {
    Cover,
    Thumbnail,
    Backdrop,
}

impl ArtSlot {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Cover => "cover",
            Self::Thumbnail => "thumbnail",
            Self::Backdrop => "backdrop",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtworkRequest {
    pub target: ItemRef,
    pub slot: ArtSlot,
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterLibrary {
    pub name: String,
    pub family: LibraryFamily,
    /// Relative to the server's configured media root.
    pub roots: Vec<String>,
    #[serde(default)]
    pub watch_for_changes: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetMembership {
    pub library: LibraryId,
    pub account_id: Uuid,
    pub shared: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanReport {
    pub inspected: u64,
    pub published: u64,
    #[serde(default)]
    pub awaiting_review: u64,
    pub unchanged: u64,
    pub unavailable: u64,
    pub quarantined: u64,
    pub warnings: u64,
}

pub const LEASE_HEADER: &str = "x-ferrex-catalog-lease";
pub const MAX_MANIFEST_BYTES: usize = 512 * 1024;
pub const MAX_DIRECTORY_BYTES: usize = 1024 * 1024;
pub const MAX_CREDITS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    pub server_id: Uuid,
    pub account_id: Uuid,
    pub policy_revision: i64,
    pub corpus_revision: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogReply<T> {
    pub version: String,
    pub scope: Scope,
    pub value: T,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Directory {
    pub access: super::content_access::ContentAccessSnapshot,
    pub libraries: Vec<CatalogLibrary>,
    /// Authorized IDs omitted by server feature settings. They already
    /// occur in the access snapshot, and convey no names or actions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub withheld: Vec<LibraryId>,
    /// Present when the server supports the scoped owner protocol. A viewing
    /// login has no management capabilities, including on libraries it owns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controls: Option<LibraryControls>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rendition {
    pub edition: EditionId,
    pub rendition: RenditionId,
    pub label: Option<String>,
    pub content: Content,
    pub available: bool,
    /// A single complete asset without segment boundaries or shared-file
    /// ambiguity. Older detail responses provide no evidence of direct play.
    #[serde(default)]
    pub whole_file: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credit {
    pub role: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtworkInfo {
    pub slot: ArtSlot,
    pub width: u32,
    pub height: u32,
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadInfo {
    pub site: String,
    pub external_id: String,
    pub channel_id: Option<String>,
    pub playlist_id: Option<String>,
    pub playlist_position: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeSong {
    pub role: String,
    pub song: Summary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Detail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overview: Option<CatalogOverview>,
    pub summary: Summary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub themes: Vec<ThemeSong>,
    /// Ordinary collection ID of the video, never the library-local item UUID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection_video: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<MediaNotes>,
    pub orderings: Vec<String>,
    pub renditions: Vec<Rendition>,
    pub credits: Vec<Credit>,
    pub more_credits: bool,
    pub artwork: Vec<ArtworkInfo>,
    pub uploaded: Option<UploadInfo>,
    pub published_on: Option<chrono::NaiveDate>,
    pub album: Option<String>,
}

impl ArtworkRequest {
    pub fn path(&self) -> String {
        format!(
            "/api/v1/catalog/{}/{}/artwork/{}/{}",
            self.target.library.0,
            self.target.item.0,
            self.slot.code(),
            self.revision
        )
    }
}

impl ResourceRequest {
    pub fn path(&self) -> String {
        format!(
            "/api/v1/catalog/{}/{}/{}/{}/{}/{}/{}",
            self.target.library.0,
            self.target.item.0,
            self.edition.0,
            self.rendition.0,
            self.part.0,
            self.manifest_revision,
            self.asset_revision
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScopedPosition {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<PlaybackEvidence>,
    pub expected: Scope,
    pub command: SavePosition,
}

/// Preview one film, episode or the playable episodes of a season or series.
/// Echo the preview's confirmation only after reviewing the affected totals.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VideoWatchRequest {
    pub expected: Scope,
    pub target: ItemRef,
    pub watched: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmation: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoWatchResult {
    pub target: ItemRef,
    pub watched: bool,
    /// Alternate versions of an episode count once.
    pub resolved: u32,
    pub changed: u32,
    /// Present on previews only. A conflict requires a fresh preview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmation: Option<String>,
}

/// Rights offered by the current login. Recheck at execution time.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryControls {
    /// May preview and set personal watched status in mixed video libraries.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub video_watch: bool,
    /// Library managers with a full login may preview and pin Music group artwork.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edit_music_covers: bool,
    /// Grid filters include the presence or absence of a published cover.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub artwork_filter: bool,
    /// This server can include loose songs and music videos on Home.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recording_shelves: bool,
    /// Existing visible Films and Series using anime release evidence.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub anime_profiles: Vec<LibraryId>,
    /// Legacy private-library action. A normal preset never implies this.
    pub create: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub presets: Vec<LibraryFamily>,
    /// Zero for viewing sessions and servers with downloads disabled.
    #[serde(default)]
    pub offline_days: u8,
    /// Older servers can offer Music and mixed copies without film transfers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub profile_downloads: bool,
    /// A full login may save and reopen an ordered queue.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resume_queue: bool,
    pub scan: bool,
    pub owned: Vec<LibraryId>,
}

/// Bind administrative actions to the reviewed account and server. These
/// requests are never implicitly replayed after a failed network exchange.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManageRequest {
    pub expected: Scope,
    pub action: LibraryAction,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum LibraryAction {
    Sources {
        family: LibraryFamily,
        parent: String,
        after: Option<String>,
    },
    Add {
        family: LibraryFamily,
        name: String,
        roots: Vec<String>,
    },
    Folders {
        parent: String,
        after: Option<String>,
    },
    Create {
        name: String,
        roots: Vec<String>,
    },
    Scan {
        library: LibraryId,
    },
    People {
        library: LibraryId,
        username: String,
        after: Option<String>,
    },
    Share {
        library: LibraryId,
        account_id: Uuid,
        revision: i64,
        shared: bool,
    },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum LibraryResult {
    Folders {
        parent: String,
        entries: Vec<SourceFolder>,
        more: bool,
    },
    Created {
        library: CatalogLibrary,
    },
    Scanned {
        library: LibraryId,
        report: ScanReport,
    },
    People {
        library: LibraryId,
        entries: Vec<Recipient>,
        more: bool,
    },
    Shared(SetMembership),
}

/// A single component below a relative parent. The parent of another
/// library may be navigable without itself being selectable.
#[derive(Clone, Serialize, Deserialize)]
pub struct SourceFolder {
    pub name: String,
    pub selectable: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Recipient {
    pub account_id: Uuid,
    pub username: String,
    pub revision: i64,
    pub shared: bool,
    /// Private membership cannot bypass the administrator's content policy.
    pub eligible: bool,
}

// Directory names and user handles should never appear in diagnostic logs.
macro_rules! private_fields {
    ($($ty:ty),+) => { $(impl std::fmt::Debug for $ty {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct(stringify!($ty)).finish_non_exhaustive()
        }
    })+ };
}
private_fields!(
    ManageRequest,
    LibraryAction,
    LibraryResult,
    SourceFolder,
    Recipient
);
