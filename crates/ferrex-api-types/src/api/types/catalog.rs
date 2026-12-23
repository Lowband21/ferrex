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
    pub revision: i64,
    pub after: ItemId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageRequest {
    pub library: LibraryId,
    pub limit: u16,
    pub cursor: Option<Cursor>,
}

impl PageRequest {
    pub fn valid(&self) -> bool {
        !self.library.0.is_nil()
            && (1..=PAGE_LIMIT).contains(&self.limit)
            && self.cursor.as_ref().is_none_or(|cursor| {
                cursor.library == self.library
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
    /// Zero creates a new position.
    pub expected_revision: i64,
    pub rendition: RenditionId,
    pub bookmark: Bookmark,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PositionReceipt {
    pub operation_id: Uuid,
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
    pub next: Option<OrderCursor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lease {
    pub id: Uuid,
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
pub struct Detail {
    pub summary: Summary,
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
    pub expected: Scope,
    pub command: SavePosition,
}

/// Rights offered by the current login. Recheck at execution time.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryControls {
    pub create: bool,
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
