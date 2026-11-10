//! Collection save: one title into one manual collection (user plan, Phase 1;
//! D1, the union of both platforms).
//!
//! Several operations run at once, each keyed by its [`OpId`]. Every write is
//! preceded by a membership read in the same operation, so an `Add` only ever
//! carries a revision that read observed. A write whose outcome is not known
//! (a lost acknowledgement, a 409, an invalid receipt) is reconciled by
//! reading membership back and is never resent blindly. Every failed write is
//! read back, whatever its status (D18): no failure ends without a read.
//!
//! Creating a collection from Save uses the server's create-once request: an
//! uncertain creation keeps its host-minted request key, and every later
//! attempt resends that same key, so it can never create a second collection.
//!
//! What an operation shows is one of three outcomes (D24, [`SavePhase`]):
//! in progress, done, or failed with one reason line and one Try again.
//! Try again ([`SaveActionKind::TryAgain`]) takes the safe step for the
//! operation's state: it reads before any write, or continues the same
//! create request. [`CollectionSaveEvent::Resumed`] takes that step once for
//! every operation whose outcome is still unknown, and Open on its title
//! shows it and takes the step too; a failure a read already confirmed waits
//! for Try again. A membership read answered 404 ends the operation: the
//! collection no longer exists. An outcome reached while its layer is not
//! visible becomes the view's one [`SaveNotice`], unless the user already saw
//! that same outcome.
//!
//! Operations whose write may still be in flight persist as bytes the host
//! stores (I5): [`CollectionSaveEffect::Persist`] and
//! [`CollectionSaveEvent::Restored`]. Each restored operation takes its safe
//! step at once.

use crate::core::{
    Authority, Availability, Controller, CopyText, MAX_WINDOW, Now, OpId,
    StatusText, Step,
};
use crate::play_intent::MediaKey;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A collection's identity.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
)]
#[serde(transparent)]
pub struct CollectionKey(pub Uuid);

/// A library's identity.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
)]
#[serde(transparent)]
pub struct LibraryKey(pub Uuid);

/// The idempotency key of one create-once request, minted by the host.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
)]
#[serde(transparent)]
pub struct RequestKey(pub Uuid);

#[cfg(feature = "uniffi")]
uniffi::custom_type!(CollectionKey, String, {
    lower: |key| key.0.to_string(),
    try_lift: |text| Ok(CollectionKey(Uuid::parse_str(&text)?)),
});
#[cfg(feature = "uniffi")]
uniffi::custom_type!(LibraryKey, String, {
    lower: |key| key.0.to_string(),
    try_lift: |text| Ok(LibraryKey(Uuid::parse_str(&text)?)),
});
#[cfg(feature = "uniffi")]
uniffi::custom_type!(RequestKey, String, {
    lower: |key| key.0.to_string(),
    try_lift: |text| Ok(RequestKey(Uuid::parse_str(&text)?)),
});

/// The kinds of title Save accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum SaveMediaKind {
    /// A movie.
    Movie,
    /// A series.
    Series,
}

/// The title being saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SaveMedia {
    /// Movie or series.
    pub kind: SaveMediaKind,
    /// The title's identity.
    pub id: MediaKey,
}

impl SaveMedia {
    /// The server's member key for this title, `movie:<uuid>` or `series:<uuid>`.
    pub fn item_key(&self) -> String {
        let kind = match self.kind {
            SaveMediaKind::Movie => "movie",
            SaveMediaKind::Series => "series",
        };
        format!("{kind}:{}", self.id.0)
    }
}

/// Which titles a collection admits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum MediaScope {
    /// Every title.
    All,
    /// Titles of these kinds.
    Kinds {
        /// Movies are admitted.
        movies: bool,
        /// Series are admitted.
        series: bool,
    },
    /// Titles of these kinds from one library.
    Library {
        /// The library.
        library: LibraryKey,
        /// Movies are admitted.
        movies: bool,
        /// Series are admitted.
        series: bool,
    },
    /// Only these member keys. Executors lower only the title's own key
    /// (I3): `[key]` when the collection admits it, otherwise none.
    Items {
        /// Admitted member keys: the title's, or none.
        item_keys: Vec<String>,
    },
}

/// A collection as the server lists it: the facts eligibility needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Destination {
    /// The collection.
    pub key: CollectionKey,
    /// Its title.
    pub title: String,
    /// Its kind is manual.
    pub kind_manual: bool,
    /// Its source is manual.
    pub source_manual: bool,
    /// It is archived.
    pub archived: bool,
    /// The owning user, when a user owns it.
    pub owner_user: Option<String>,
    /// Its visibility is private.
    pub private: bool,
    /// Its scope is the owning user.
    pub user_scope: bool,
    /// Which titles it admits.
    pub media_scope: MediaScope,
    /// Its revision when listed.
    pub revision: u64,
}

/// The authority Save runs under and the capability eligibility needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SaveBinding {
    /// Signed-in account and server; any change drops every operation (S9).
    pub authority: Authority,
    /// The account may write any user's manual collections.
    pub admin: bool,
}

/// What an uncertain write was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum WriteKind {
    /// Adding the title.
    Save,
    /// Removing the title this operation added.
    Undo,
}

/// How a settled operation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum SaveOutcome {
    /// The server confirmed this operation added the title.
    Added,
    /// The title was already a member; nothing was added.
    AlreadyPresent,
    /// The server could not add the title.
    Unavailable,
    /// A read after an uncertain write found the title present.
    PresentAfterRead {
        /// The uncertain write.
        kind: WriteKind,
    },
    /// A read after an uncertain save found the title absent.
    AbsentAfterRead,
    /// The title is no longer a member after Undo.
    Removed,
    /// A membership read was answered 404: the collection no longer exists.
    /// The operation is over and nothing checks it again. (A write answered
    /// 404 is read back first: on the add route 404 also means a title the
    /// account cannot add.)
    Gone {
        /// The write this operation was making.
        kind: WriteKind,
    },
}

/// Why no write was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum NotSentReason {
    /// The read before the write failed.
    ReadFailed,
    /// The read returned an older revision than one already observed.
    Stale,
}

/// Where a layer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum LayerState {
    /// Listing writable collections.
    Loading,
    /// Choosing a destination.
    Choosing,
    /// The list could not be loaded.
    LoadFailed,
    /// The host could not name the title.
    TitleUnavailable,
    /// Naming a new collection.
    Naming,
    /// Creating the new collection.
    Creating,
    /// The creation's outcome is not known.
    CreationUncertain,
    /// Reading membership before the write.
    ReadingBeforeSave,
    /// Adding the title.
    Saving,
    /// Removing the title.
    Undoing,
    /// Reading membership back after an uncertain write.
    Reading {
        /// The uncertain write.
        kind: WriteKind,
    },
    /// The write's outcome is still not known.
    Unconfirmed {
        /// The uncertain write.
        kind: WriteKind,
    },
    /// Nothing was written.
    NotSent {
        /// Why.
        reason: NotSentReason,
    },
    /// The operation ended.
    Settled {
        /// How.
        outcome: SaveOutcome,
    },
}

impl LayerState {
    /// The outcome is unknown because its check could not run: Open,
    /// Resumed and a restore take its safe step (D24).
    fn unknown(self) -> bool {
        matches!(
            self,
            Self::Unconfirmed { .. }
                | Self::CreationUncertain
                | Self::NotSent {
                    reason: NotSentReason::ReadFailed
                }
        )
    }

    fn busy(self) -> bool {
        matches!(
            self,
            Self::Loading
                | Self::Creating
                | Self::ReadingBeforeSave
                | Self::Saving
                | Self::Undoing
                | Self::Reading { .. }
        )
    }
}

/// What an operation shows (D24): exactly one of three outcomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum SavePhase {
    /// Saving or removing, or checking an earlier attempt; closing the layer
    /// does not cancel it.
    InProgress,
    /// Saved to the collection, or removed from it.
    Done,
    /// Could not save or remove; the layer gives one reason and, when a safe
    /// step exists, Try again.
    Failed,
}

/// An action a layer offers. Destination rows and the name field are separate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum SaveActionKind {
    /// Save to the selected destination.
    Submit,
    /// Show the previous page of destinations.
    PreviousPage,
    /// Show the next page of destinations.
    NextPage,
    /// Name a new collection.
    NewCollection,
    /// Create the named collection and save to it.
    CreateAndSave,
    /// Return from naming to the destinations.
    CancelNewCollection,
    /// The one recovery action (D24). Rust decides what it does from the
    /// layer's state: it reads membership before any write, continues the
    /// same create request, or lists the collections again. It never resends
    /// a refused write without a read first.
    TryAgain,
    /// A new save after Undo removed the title.
    SaveAgain,
    /// Remove the title this operation added.
    Undo,
    /// Open the destination collection.
    ViewCollection,
    /// Choose a different destination for this title.
    ChangeDestination,
    /// Close the layer; the operation continues.
    Dismiss,
}

/// One action, in the order hosts present and traverse them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SaveAction {
    /// What it does.
    pub kind: SaveActionKind,
    /// Sentence-style label (desktop).
    pub label: CopyText,
    /// Compact label (phone, TV).
    pub short: CopyText,
    /// Whether it can be taken now.
    pub availability: Availability,
    /// The layer's primary action.
    pub primary: bool,
}

/// One destination on the current page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DestinationRow {
    /// The collection.
    pub key: CollectionKey,
    /// Its title.
    pub title: String,
    /// The row's full label: title, selection and pending-check marks.
    pub label: String,
    /// It is the selected destination.
    pub selected: bool,
    /// An earlier save of this title to it is still unresolved; choosing it
    /// shows that operation and takes its safe step instead of writing again.
    pub needs_check: bool,
}

/// Where the destination window is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PageInfo {
    /// Zero-based page.
    pub index: u32,
    /// Number of pages.
    pub count: u32,
    /// Eligible destinations in all pages.
    pub total: u32,
}

/// The new collection's name field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct NameField {
    /// The name as typed.
    pub value: String,
    /// Why it cannot be used yet.
    pub error: Option<CopyText>,
}

/// A logical focus target; hosts map it onto their own focus state (I6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum SaveFocus {
    /// A destination row.
    Destination {
        /// Its collection.
        key: CollectionKey,
    },
    /// The name field.
    NameField,
    /// An action.
    Action {
        /// Its kind.
        kind: SaveActionKind,
    },
}

/// The visible Save layer: a chooser or one operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SaveLayer {
    /// Layer identity; for an operation, its [`OpId`]. Events name it.
    pub id: OpId,
    /// The layer is an operation rather than a chooser.
    pub operation: bool,
    /// The title being saved.
    pub media: SaveMedia,
    /// Its name.
    pub title: String,
    /// The selected or written destination's title.
    pub destination: Option<String>,
    /// The selected or written destination.
    pub destination_key: Option<CollectionKey>,
    /// Where the layer is.
    pub state: LayerState,
    /// The operation's outcome (D24); absent for choosers.
    pub phase: Option<SavePhase>,
    /// Work is in flight; closing the layer does not cancel it.
    pub busy: bool,
    /// The current page of destinations (choosers only).
    pub destinations: Vec<DestinationRow>,
    /// The page, when destinations are listed.
    pub page: Option<PageInfo>,
    /// The name field, while naming.
    pub name: Option<NameField>,
    /// The layer's status: one short line, the same in both lengths (D24).
    pub status: Option<StatusText>,
    /// At most one short line under the status: a failure's reason, or a
    /// chooser's hint (D24).
    pub notes: Vec<CopyText>,
    /// Actions in presentation and traversal order.
    pub actions: Vec<SaveAction>,
    /// Where focus belongs when this state is entered.
    pub focus: Option<SaveFocus>,
}

/// One operation in the recent list, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RecentSave {
    /// The operation; `Reopen` shows it.
    pub op: OpId,
    /// The title being saved.
    pub media: SaveMedia,
    /// Its name.
    pub title: String,
    /// The destination's title, once known.
    pub destination: Option<String>,
    /// The destination, once known.
    pub destination_key: Option<CollectionKey>,
    /// Undo is available for this operation.
    pub undoable: bool,
    /// Where it is.
    pub state: LayerState,
    /// Its outcome (D24).
    pub phase: SavePhase,
    /// Its status: the same line its layer shows.
    pub status: StatusText,
}

/// An outcome reached while its layer was not visible (D24): after a
/// restart, or after the layer was closed. Hosts show it once and send
/// [`CollectionSaveEvent::NoticeShown`]; tapping it sends
/// [`CollectionSaveEvent::Reopen`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SaveNotice {
    /// The operation.
    pub op: OpId,
    /// One line naming the title, the collection and the outcome.
    pub text: CopyText,
    /// The outcome is a failure rather than done.
    pub failed: bool,
}

/// The highest revision observed for one collection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ObservedRevision {
    /// The collection.
    pub collection: CollectionKey,
    /// Its highest observed revision.
    pub revision: u64,
}

/// What hosts render.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CollectionSaveView {
    /// The visible layer, if any.
    pub layer: Option<SaveLayer>,
    /// Recent operations, newest first (bounded).
    pub recent: Vec<RecentSave>,
    /// Highest observed revision per collection, by collection key (bounded).
    pub observed: Vec<ObservedRevision>,
    /// The newest outcome reached out of sight, until shown, reopened or
    /// superseded (at most one).
    pub notice: Option<SaveNotice>,
}

/// How a request failed, as the executor saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum SaveFailure {
    /// The server answered with this HTTP status.
    Http {
        /// The status.
        status: u16,
    },
    /// No answer arrived: the request may or may not have reached the server.
    Network,
    /// An answer arrived that could not be used (empty, unparsable, an
    /// incomplete or inconsistent paged read).
    Invalid,
}

/// The status of one added item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum AddStatus {
    /// Added.
    Added,
    /// Already a member.
    AlreadyPresent,
    /// Skipped as a duplicate.
    DuplicateSkipped,
    /// Unavailable to add.
    Unavailable,
}

/// One item in an add receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct AddedItem {
    /// The member key.
    pub item_key: String,
    /// What happened to it.
    pub status: AddStatus,
}

/// The server's answer to an add.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct AddReceipt {
    /// The collection written.
    pub collection: CollectionKey,
    /// Per-item results.
    pub items: Vec<AddedItem>,
    /// The collection's revision after the write.
    pub revision: u64,
}

/// The server's answer to a remove.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RemoveReceipt {
    /// The collection written.
    pub collection: CollectionKey,
    /// Keys removed.
    pub removed: Vec<String>,
    /// Keys that were not members.
    pub missing: Vec<String>,
    /// The collection's revision after the write.
    pub revision: u64,
}

/// An effect's result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum SaveResult {
    /// One window of the manual collections the server listed, in server
    /// order: at most [`MAX_WINDOW`] destinations, each lowered to the
    /// title's item key (I3). Windows accumulate under the listing's
    /// operation until one arrives with `more` false.
    Destinations {
        /// This window's collections.
        destinations: Vec<Destination>,
        /// More windows follow under the same operation.
        more: bool,
    },
    /// A complete, consistent membership read in edit mode.
    Membership {
        /// The collection read.
        collection: CollectionKey,
        /// Its revision across every page.
        revision: u64,
        /// The title's member key was present.
        present: bool,
    },
    /// The add receipt.
    Added {
        /// The receipt.
        receipt: AddReceipt,
    },
    /// The remove receipt.
    Removed {
        /// The receipt.
        receipt: RemoveReceipt,
    },
    /// The create-once answer.
    Created {
        /// The request key it answers.
        request: RequestKey,
        /// The collection it created or replayed.
        destination: Destination,
    },
    /// The request failed.
    Failed {
        /// How.
        failure: SaveFailure,
    },
}

/// Events the controller accepts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum CollectionSaveEvent {
    /// The account, server, session or capability, or none. Any change drops
    /// every chooser and operation, so their late results are dropped (S9).
    /// Hosts send it before delivering any result.
    Bind {
        /// The binding, or none when signed out.
        binding: Option<SaveBinding>,
    },
    /// Save was asked for a title. Shows its operation still in progress,
    /// with an unknown outcome (taking its safe step once) or still
    /// undoable; after a definitive outcome, a fresh chooser (D19, D24).
    Open {
        /// The title.
        media: SaveMedia,
        /// Its name, if the host has it.
        title: Option<String>,
        /// Its library, if the host knows it.
        library: Option<LibraryKey>,
    },
    /// Show an operation from the recent list.
    Reopen {
        /// The operation.
        op: OpId,
    },
    /// Close a layer, if it is still the visible one.
    Dismiss {
        /// The layer.
        layer: OpId,
    },
    /// Select a destination in a chooser.
    Choose {
        /// The chooser.
        layer: OpId,
        /// The destination.
        destination: CollectionKey,
    },
    /// The new collection's name changed.
    NameChanged {
        /// The chooser.
        layer: OpId,
        /// The name as typed.
        name: String,
    },
    /// Create the named collection and save to it.
    CreateAndSave {
        /// The chooser.
        layer: OpId,
        /// A fresh create-once key, minted by the host.
        request: RequestKey,
    },
    /// Take one of a layer's actions.
    Activate {
        /// The layer.
        layer: OpId,
        /// The action.
        action: SaveActionKind,
    },
    /// Another owner (a collection view or preview) read this revision.
    ObservedRevision {
        /// The collection.
        collection: CollectionKey,
        /// The revision it read.
        revision: u64,
    },
    /// Bytes the host stored for `slot`, delivered once after the first Bind.
    Restored {
        /// The slot.
        slot: String,
        /// The stored bytes.
        bytes: Vec<u8>,
    },
    /// The connection became usable again, or the app returned to the
    /// foreground. Hosts send it without checking anything themselves; each
    /// operation whose outcome is still unknown, and a failed listing, takes
    /// its safe step once (D24).
    Resumed,
    /// The host showed the notice for `op`; it clears.
    NoticeShown {
        /// The operation the notice named.
        op: OpId,
    },
    /// An effect finished. Dropped unless `op` is still awaited (I2).
    Effect {
        /// The effect's operation.
        op: OpId,
        /// Its result.
        result: SaveResult,
    },
}

/// Work for the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum CollectionSaveEffect {
    /// List every manual collection, all pages; report them as
    /// `Destinations` windows of at most [`MAX_WINDOW`], each explicit-items
    /// scope lowered to `item_key` alone (I3).
    ListDestinations {
        /// Operation to report back.
        op: OpId,
        /// Authority to read under.
        authority: Authority,
        /// The title's member key, the only one an explicit-items scope
        /// carries back.
        item_key: String,
    },
    /// Read membership completely in edit mode; report `Membership`.
    ReadMembership {
        /// Operation to report back.
        op: OpId,
        /// Authority to read under.
        authority: Authority,
        /// The collection.
        collection: CollectionKey,
        /// The title whose member key to look for.
        media: SaveMedia,
    },
    /// Add the title, deduplicating, at this revision; report `Added`.
    Add {
        /// Operation to report back.
        op: OpId,
        /// Authority to write under.
        authority: Authority,
        /// The collection.
        collection: CollectionKey,
        /// The title.
        media: SaveMedia,
        /// The revision the read observed.
        expected_revision: u64,
    },
    /// Remove the title at this revision; report `Removed`.
    Remove {
        /// Operation to report back.
        op: OpId,
        /// Authority to write under.
        authority: Authority,
        /// The collection.
        collection: CollectionKey,
        /// The title.
        media: SaveMedia,
        /// The revision the add returned.
        expected_revision: u64,
    },
    /// Create a private manual collection for movies and series, owned by the
    /// authority's account, once per request key; report `Created`.
    Create {
        /// Operation to report back.
        op: OpId,
        /// Authority to write under.
        authority: Authority,
        /// The create-once key.
        request: RequestKey,
        /// The collection's name.
        name: String,
    },
    /// Navigate to the collection. Return navigation stays with the host.
    OpenCollection {
        /// The collection.
        collection: CollectionKey,
        /// Its title.
        title: String,
    },
    /// Store these bytes for `slot`, replacing what was stored. Empty bytes
    /// mean nothing is pending.
    Persist {
        /// The slot.
        slot: String,
        /// The bytes.
        bytes: Vec<u8>,
    },
}

/// The slot pending operations persist in.
pub const PERSIST_SLOT: &str = "collection_save.pending";
/// The most operations kept; the oldest settled ones are dropped first.
pub const MAX_OPS: usize = 32;
/// The largest destination page.
pub const MAX_PAGE: u32 = 256;
/// The most observed revisions kept.
pub const MAX_OBSERVED: usize = 256;
/// The longest collection name, in bytes after trimming.
pub const MAX_NAME_BYTES: usize = 512;

/// Copy owned by this area (D5): stable keys and English text.
pub mod copy {
    /// Fallback name for a new collection.
    pub const DEFAULT_NAME: &str = "Saved titles";
}

fn text(key: &str, en: impl Into<String>) -> CopyText {
    CopyText::new(key, en)
}

fn status(key: &str, short: &str, detail: &str) -> StatusText {
    StatusText::new(key, short, detail)
}

/// Why a name cannot be used, or `None`.
pub fn name_error(name: &str) -> Option<CopyText> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        Some(text(
            "collection_save.name.empty",
            "Enter a collection name.",
        ))
    } else if trimmed.len() > MAX_NAME_BYTES {
        Some(text(
            "collection_save.name.too_long",
            "This name is too long.",
        ))
    } else {
        None
    }
}

/// Whether `binding` may save `media` from `library` into `destination`:
/// a live manual collection the account owns (or any, for an admin) that
/// admits the title, and for a library scope only from that library.
pub fn eligible(
    destination: &Destination,
    binding: &SaveBinding,
    media: &SaveMedia,
    library: Option<LibraryKey>,
) -> bool {
    let owned = binding.admin
        || destination.owner_user.as_deref()
            == Some(binding.authority.account.0.as_str());
    let kind_ok = |movies: bool, series: bool| match media.kind {
        SaveMediaKind::Movie => movies,
        SaveMediaKind::Series => series,
    };
    let scope_ok = match &destination.media_scope {
        MediaScope::All => true,
        MediaScope::Kinds { movies, series } => kind_ok(*movies, *series),
        MediaScope::Library {
            library: scoped,
            movies,
            series,
        } => library == Some(*scoped) && kind_ok(*movies, *series),
        MediaScope::Items { item_keys } => {
            let key = media.item_key();
            item_keys.contains(&key)
        }
    };
    destination.kind_manual
        && destination.source_manual
        && !destination.archived
        && owned
        && scope_ok
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    key: CollectionKey,
    title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Creation {
    request: RequestKey,
    name: String,
    /// The created collection is not private to its owner.
    changed: bool,
    /// The created collection cannot take this title.
    unwritable: bool,
}

/// Why the latest attempt failed: the reason line only (D24), never a
/// decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cause {
    /// No answer arrived.
    Offline,
    /// A 4xx other than 409.
    Refused,
    /// A 5xx.
    ServerError,
    /// A 409, or a read older than one already observed.
    Changed,
    /// An answer that could not be used.
    Unreadable,
    /// A creation answer for another request or owner.
    Mismatch,
    /// A listing that repeated a collection.
    ListChanged,
}

fn cause_of(failure: SaveFailure) -> Cause {
    match failure {
        SaveFailure::Network => Cause::Offline,
        SaveFailure::Http { status: 409 } => Cause::Changed,
        SaveFailure::Http { status } if status >= 500 => Cause::ServerError,
        SaveFailure::Http { .. } => Cause::Refused,
        SaveFailure::Invalid => Cause::Unreadable,
    }
}

#[derive(Debug, Clone)]
struct SaveOp {
    id: OpId,
    media: SaveMedia,
    title: String,
    library: Option<LibraryKey>,
    target: Option<Target>,
    creation: Option<Creation>,
    state: LayerState,
    pending: Option<OpId>,
    expected: u64,
    grant: Option<u64>,
    cause: Option<Cause>,
    /// The read under way is a safe step: it writes when the read shows the
    /// write is still needed (absent for Save, present for Undo). Cleared
    /// when that write is sent and on every settle, so a read-back after a
    /// failed write never writes.
    retrying: bool,
    /// The outcome the user last saw, on screen or as a shown notice, as
    /// (status key, reason key); in memory only, never persisted. An
    /// outcome reached out of sight sets a notice only when it differs.
    seen: Option<Seen>,
}

type Seen = (String, Option<String>);

impl SaveOp {
    fn new(
        id: OpId,
        media: SaveMedia,
        title: String,
        library: Option<LibraryKey>,
        state: LayerState,
    ) -> Self {
        Self {
            id,
            media,
            title,
            library,
            target: None,
            creation: None,
            state,
            pending: None,
            expected: 0,
            grant: None,
            cause: None,
            retrying: false,
            seen: None,
        }
    }

    /// A fresh save may follow: false once a created collection changed or
    /// cannot take the title, which needs a new destination decision.
    fn fresh_save_allowed(&self) -> bool {
        self.creation
            .as_ref()
            .is_none_or(|c| !c.changed && !c.unwritable)
    }

    fn unresolved(&self) -> bool {
        matches!(
            self.state,
            LayerState::Saving
                | LayerState::Undoing
                | LayerState::Reading { .. }
                | LayerState::Unconfirmed { .. }
        )
    }

    /// The write record to persist, if a write may still be in flight.
    fn record(&self) -> Option<Record> {
        let kind = match self.state {
            LayerState::Creating | LayerState::CreationUncertain => {
                RecordKind::Creation
            }
            LayerState::Saving
            | LayerState::Reading {
                kind: WriteKind::Save,
            }
            | LayerState::Unconfirmed {
                kind: WriteKind::Save,
            } => RecordKind::Save,
            LayerState::Undoing
            | LayerState::Reading {
                kind: WriteKind::Undo,
            }
            | LayerState::Unconfirmed {
                kind: WriteKind::Undo,
            } => RecordKind::Undo,
            _ => return None,
        };
        let target = match kind {
            RecordKind::Creation => None,
            _ => Some(self.target.clone()?),
        };
        let creation = match kind {
            RecordKind::Creation => {
                Some(self.creation.as_ref().map(|creation| {
                    (creation.request, creation.name.clone())
                })?)
            }
            _ => None,
        };
        Some(Record {
            kind,
            media: self.media,
            title: self.title.clone(),
            library: self.library,
            target,
            creation,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChooserState {
    Loading,
    Choosing,
    LoadFailed { cause: Cause },
    TitleUnavailable,
    Naming,
}

#[derive(Debug, Clone)]
struct Chooser {
    layer: OpId,
    media: SaveMedia,
    title: String,
    library: Option<LibraryKey>,
    state: ChooserState,
    pending: Option<OpId>,
    destinations: Vec<Destination>,
    /// Every key the listing under way has delivered, for the duplicate check.
    listed: Vec<CollectionKey>,
    selected: Option<CollectionKey>,
    page: u32,
    name: String,
}

/// The collection-save controller.
#[derive(Debug, Clone)]
pub struct CollectionSave {
    page_size: u32,
    binding: Option<SaveBinding>,
    chooser: Option<Chooser>,
    ops: Vec<SaveOp>,
    observed: Vec<ObservedRevision>,
    visible: Option<OpId>,
    notice: Option<SaveNotice>,
    restored: bool,
    persisted: Vec<u8>,
    next_op: u64,
    revision: u64,
    view: CollectionSaveView,
}

impl Default for CollectionSave {
    fn default() -> Self {
        Self::new(MAX_PAGE)
    }
}

impl CollectionSave {
    /// A controller that shows `page_size` destinations per page (1 to
    /// [`MAX_PAGE`]).
    pub fn new(page_size: u32) -> Self {
        Self {
            page_size: page_size.clamp(1, MAX_PAGE),
            binding: None,
            chooser: None,
            ops: Vec::new(),
            observed: Vec::new(),
            visible: None,
            notice: None,
            restored: false,
            persisted: Vec::new(),
            next_op: 0,
            revision: 0,
            view: CollectionSaveView::default(),
        }
    }

    fn mint(&mut self) -> OpId {
        self.next_op += 1;
        OpId(self.next_op)
    }

    fn observed_revision(&self, collection: CollectionKey) -> Option<u64> {
        self.observed
            .iter()
            .find(|entry| entry.collection == collection)
            .map(|entry| entry.revision)
    }

    /// Record `revision` for `collection` (monotonic) and revoke every Undo
    /// grant on it that is no longer the highest revision.
    fn observe(&mut self, collection: CollectionKey, revision: u64) {
        let highest = match self
            .observed
            .iter_mut()
            .find(|entry| entry.collection == collection)
        {
            Some(entry) => {
                entry.revision = entry.revision.max(revision);
                entry.revision
            }
            None => {
                if self.observed.len() >= MAX_OBSERVED {
                    self.observed.remove(0);
                }
                self.observed.push(ObservedRevision {
                    collection,
                    revision,
                });
                revision
            }
        };
        for op in &mut self.ops {
            if op.target.as_ref().is_some_and(|t| t.key == collection)
                && op.grant.is_some_and(|grant| grant != highest)
            {
                op.grant = None;
            }
        }
    }

    fn stale(&self, collection: CollectionKey, revision: u64) -> bool {
        self.observed_revision(collection)
            .is_some_and(|highest| revision < highest)
    }

    fn authority(&self) -> Option<Authority> {
        self.binding
            .as_ref()
            .map(|binding| binding.authority.clone())
    }

    fn op_mut(&mut self, id: OpId) -> Option<&mut SaveOp> {
        self.ops.iter_mut().find(|op| op.id == id)
    }

    fn push_op(&mut self, op: SaveOp) {
        if self.ops.len() >= MAX_OPS
            && let Some(oldest) = self
                .ops
                .iter()
                .position(|op| !op.state.busy() && !op.unresolved())
        {
            self.ops.remove(oldest);
        }
        self.visible = Some(op.id);
        self.chooser = None;
        self.ops.push(op);
    }

    fn bind(&mut self, binding: Option<SaveBinding>) {
        if self.binding == binding {
            return;
        }
        self.binding = binding;
        self.chooser = None;
        self.ops.clear();
        self.observed.clear();
        self.visible = None;
        self.restored = false;
    }

    /// Start a membership read for `op`.
    fn read(
        &mut self,
        op: OpId,
        state: LayerState,
        fx: &mut Vec<CollectionSaveEffect>,
    ) {
        let Some(authority) = self.authority() else {
            return;
        };
        let effect = self.mint();
        let Some(op) = self.op_mut(op) else {
            return;
        };
        let Some(target) = &op.target else {
            return;
        };
        op.state = state;
        op.pending = Some(effect);
        fx.push(CollectionSaveEffect::ReadMembership {
            op: effect,
            authority,
            collection: target.key,
            media: op.media,
        });
    }

    fn reads_back(
        &mut self,
        op: OpId,
        kind: WriteKind,
        cause: Cause,
        fx: &mut Vec<CollectionSaveEffect>,
    ) {
        if let Some(op) = self.op_mut(op) {
            op.cause = Some(cause);
            op.grant = None;
            op.retrying = false;
        }
        self.read(op, LayerState::Reading { kind }, fx);
    }

    /// The safe step for `id`'s state (D24): what Try again, `Resumed` and a
    /// restore do. It reads before any write and resends a creation only
    /// with its own request key; a step already in flight starts nothing.
    fn safe_step(&mut self, id: OpId, fx: &mut Vec<CollectionSaveEffect>) {
        let Some(op) = self.ops.iter().find(|op| op.id == id) else {
            return;
        };
        if op.pending.is_some() {
            return;
        }
        let fresh = op.fresh_save_allowed();
        let kind = match op.state {
            LayerState::Unconfirmed { kind } => kind,
            LayerState::Settled {
                outcome:
                    SaveOutcome::PresentAfterRead {
                        kind: WriteKind::Undo,
                    },
            } => WriteKind::Undo,
            LayerState::CreationUncertain => return self.send_create(id, fx),
            LayerState::NotSent { .. }
            | LayerState::Settled {
                outcome: SaveOutcome::AbsentAfterRead,
            } if fresh => {
                return self.read(id, LayerState::ReadingBeforeSave, fx);
            }
            _ => return,
        };
        self.read(id, LayerState::Reading { kind }, fx);
        // A created collection that changed is only read: saving to it needs
        // a new destination decision.
        let write = kind == WriteKind::Undo || fresh;
        if let Some(op) = self.op_mut(id)
            && op.pending.is_some()
        {
            op.retrying = write;
        }
    }

    /// Every operation whose outcome is unknown, and a failed listing, takes
    /// its safe step once. A failure a read already confirmed waits for Try
    /// again.
    fn resumed(&mut self, fx: &mut Vec<CollectionSaveEffect>) {
        if self.binding.is_none() {
            return;
        }
        if let Some(chooser) = &self.chooser
            && matches!(chooser.state, ChooserState::LoadFailed { .. })
        {
            self.list_again(chooser.layer, fx);
        }
        let unknown: Vec<OpId> = self
            .ops
            .iter()
            .filter(|op| op.state.unknown())
            .map(|op| op.id)
            .collect();
        for id in unknown {
            self.safe_step(id, fx);
        }
    }

    fn list_again(&mut self, layer: OpId, fx: &mut Vec<CollectionSaveEffect>) {
        let Some(authority) = self.authority() else {
            return;
        };
        let effect = self.mint();
        let Some(chooser) = self.chooser_at(layer) else {
            return;
        };
        chooser.state = ChooserState::Loading;
        chooser.pending = Some(effect);
        chooser.destinations.clear();
        chooser.listed.clear();
        let item_key = chooser.media.item_key();
        fx.push(CollectionSaveEffect::ListDestinations {
            op: effect,
            authority,
            item_key,
        });
    }

    fn open(
        &mut self,
        media: SaveMedia,
        title: Option<String>,
        library: Option<LibraryKey>,
        fx: &mut Vec<CollectionSaveEffect>,
    ) {
        let Some(authority) = self.authority() else {
            return;
        };
        // Its operation that is not settled first: in progress, or with an
        // outcome still unknown, which takes its safe step once, as Resumed
        // would. Then one still undoable. A definitive outcome gets a fresh
        // chooser, which reads current membership (D19, D24).
        let reopen = self
            .ops
            .iter()
            .rev()
            .find(|op| {
                op.media == media && (op.state.busy() || op.state.unknown())
            })
            .or_else(|| {
                self.ops.iter().rev().find(|op| {
                    op.media == media && undo_live(op, &self.observed)
                })
            });
        if let Some(op) = reopen.map(|op| op.id) {
            self.visible = Some(op);
            self.chooser = None;
            return self.safe_step(op, fx);
        }
        let layer = self.mint();
        let (state, pending, title) = match title {
            Some(title) if !title.trim().is_empty() => {
                let effect = self.mint();
                fx.push(CollectionSaveEffect::ListDestinations {
                    op: effect,
                    authority,
                    item_key: media.item_key(),
                });
                (ChooserState::Loading, Some(effect), title)
            }
            _ => (ChooserState::TitleUnavailable, None, String::new()),
        };
        self.chooser = Some(Chooser {
            layer,
            media,
            title,
            library,
            state,
            pending,
            destinations: Vec::new(),
            listed: Vec::new(),
            selected: None,
            page: 0,
            name: String::new(),
        });
        self.visible = Some(layer);
    }

    fn chooser_at(&mut self, layer: OpId) -> Option<&mut Chooser> {
        self.chooser.as_mut().filter(|c| c.layer == layer)
    }

    fn unresolved_op(
        &self,
        media: SaveMedia,
        collection: CollectionKey,
    ) -> Option<OpId> {
        self.ops
            .iter()
            .rev()
            .find(|op| {
                op.media == media
                    && op.unresolved()
                    && op.target.as_ref().is_some_and(|t| t.key == collection)
            })
            .map(|op| op.id)
    }

    fn choose(
        &mut self,
        layer: OpId,
        destination: CollectionKey,
        fx: &mut Vec<CollectionSaveEffect>,
    ) {
        let page_size = self.page_size as usize;
        let Some(chooser) = self.chooser_at(layer) else {
            return;
        };
        let start = chooser.page as usize * page_size;
        let on_page = chooser
            .destinations
            .iter()
            .skip(start)
            .take(page_size)
            .any(|d| d.key == destination);
        if chooser.state != ChooserState::Choosing || !on_page {
            return;
        }
        let media = chooser.media;
        if let Some(op) = self.unresolved_op(media, destination) {
            // The pair's earlier write is unresolved: show it and never write
            // blindly. An unconfirmed save takes its safe step (read, then add
            // only if absent); an unconfirmed Undo is only read, since choosing
            // a destination never asks to remove.
            self.visible = Some(op);
            self.chooser = None;
            match self.ops.iter().find(|o| o.id == op).map(|o| o.state) {
                Some(LayerState::Unconfirmed {
                    kind: WriteKind::Save,
                }) => self.safe_step(op, fx),
                Some(LayerState::Unconfirmed {
                    kind: WriteKind::Undo,
                }) => self.read(
                    op,
                    LayerState::Reading {
                        kind: WriteKind::Undo,
                    },
                    fx,
                ),
                _ => {}
            }
            return;
        }
        if let Some(chooser) = self.chooser_at(layer) {
            chooser.selected = Some(destination);
        }
    }

    fn submit(&mut self, layer: OpId, fx: &mut Vec<CollectionSaveEffect>) {
        let Some(binding) = self.binding.clone() else {
            return;
        };
        let Some(chooser) = self.chooser.clone().filter(|c| c.layer == layer)
        else {
            return;
        };
        if chooser.state != ChooserState::Choosing {
            return;
        }
        let Some(destination) = chooser
            .selected
            .and_then(|key| chooser.destinations.iter().find(|d| d.key == key))
            .filter(|d| eligible(d, &binding, &chooser.media, chooser.library))
        else {
            return;
        };
        if self.unresolved_op(chooser.media, destination.key).is_some() {
            return;
        }
        let id = self.mint();
        self.push_op(SaveOp {
            target: Some(Target {
                key: destination.key,
                title: destination.title.clone(),
            }),
            ..SaveOp::new(
                id,
                chooser.media,
                chooser.title.clone(),
                chooser.library,
                LayerState::ReadingBeforeSave,
            )
        });
        self.read(id, LayerState::ReadingBeforeSave, fx);
    }

    fn create(
        &mut self,
        layer: OpId,
        request: RequestKey,
        fx: &mut Vec<CollectionSaveEffect>,
    ) {
        let Some(chooser) = self.chooser.clone().filter(|c| c.layer == layer)
        else {
            return;
        };
        if chooser.state != ChooserState::Naming
            || name_error(&chooser.name).is_some()
        {
            return;
        }
        let id = self.mint();
        self.push_op(SaveOp {
            creation: Some(Creation {
                request,
                name: chooser.name.trim().to_owned(),
                changed: false,
                unwritable: false,
            }),
            ..SaveOp::new(
                id,
                chooser.media,
                chooser.title.clone(),
                chooser.library,
                LayerState::Creating,
            )
        });
        self.send_create(id, fx);
    }

    fn send_create(&mut self, id: OpId, fx: &mut Vec<CollectionSaveEffect>) {
        let Some(authority) = self.authority() else {
            return;
        };
        let effect = self.mint();
        let Some(op) = self.op_mut(id) else {
            return;
        };
        let Some(creation) = &op.creation else {
            return;
        };
        op.state = LayerState::Creating;
        op.pending = Some(effect);
        fx.push(CollectionSaveEffect::Create {
            op: effect,
            authority,
            request: creation.request,
            name: creation.name.clone(),
        });
    }

    fn activate(
        &mut self,
        layer: OpId,
        action: SaveActionKind,
        fx: &mut Vec<CollectionSaveEffect>,
    ) {
        if action == SaveActionKind::Dismiss {
            return self.dismiss(layer);
        }
        // An action is taken only if the layer offers it enabled right now.
        let offered = self.render_layer(layer).is_some_and(|rendered| {
            rendered.actions.iter().any(|a| {
                a.kind == action && a.availability == Availability::Enabled
            })
        });
        if !offered {
            return;
        }
        if self.chooser.as_ref().is_some_and(|c| c.layer == layer) {
            return self.chooser_action(layer, action, fx);
        }
        let Some(op) = self.ops.iter().find(|op| op.id == layer).cloned()
        else {
            return;
        };
        match action {
            SaveActionKind::TryAgain => self.safe_step(op.id, fx),
            SaveActionKind::SaveAgain => {
                let id = self.mint();
                self.push_op(SaveOp {
                    target: op.target,
                    ..SaveOp::new(
                        id,
                        op.media,
                        op.title,
                        op.library,
                        LayerState::ReadingBeforeSave,
                    )
                });
                self.read(id, LayerState::ReadingBeforeSave, fx);
            }
            SaveActionKind::Undo => {
                let (Some(authority), Some(target), Some(grant)) =
                    (self.authority(), op.target.clone(), op.grant)
                else {
                    return;
                };
                let effect = self.mint();
                if let Some(op) = self.op_mut(layer) {
                    op.state = LayerState::Undoing;
                    op.pending = Some(effect);
                    op.grant = None;
                    op.expected = grant;
                }
                fx.push(CollectionSaveEffect::Remove {
                    op: effect,
                    authority,
                    collection: target.key,
                    media: op.media,
                    expected_revision: grant,
                });
            }
            SaveActionKind::ChangeDestination => {
                self.open_chooser(op.media, op.title, op.library, fx)
            }
            SaveActionKind::ViewCollection => {
                if let Some(target) = op.target {
                    self.visible = None;
                    fx.push(CollectionSaveEffect::OpenCollection {
                        collection: target.key,
                        title: target.title,
                    });
                }
            }
            _ => {}
        }
    }

    fn chooser_action(
        &mut self,
        layer: OpId,
        action: SaveActionKind,
        fx: &mut Vec<CollectionSaveEffect>,
    ) {
        let page_size = self.page_size;
        match action {
            SaveActionKind::Submit => self.submit(layer, fx),
            SaveActionKind::TryAgain => self.list_again(layer, fx),
            _ => {
                let Some(chooser) = self.chooser_at(layer) else {
                    return;
                };
                match action {
                    SaveActionKind::PreviousPage => {
                        chooser.page = chooser.page.saturating_sub(1)
                    }
                    SaveActionKind::NextPage => {
                        if (chooser.page + 1) * page_size
                            < chooser.destinations.len() as u32
                        {
                            chooser.page += 1;
                        }
                    }
                    SaveActionKind::NewCollection => {
                        chooser.state = ChooserState::Naming;
                        chooser.name = if name_error(&chooser.title).is_none() {
                            chooser.title.clone()
                        } else {
                            copy::DEFAULT_NAME.to_owned()
                        };
                    }
                    SaveActionKind::CancelNewCollection => {
                        chooser.state = ChooserState::Choosing
                    }
                    _ => {}
                }
            }
        }
    }

    /// A fresh chooser for `media`, whatever its operations are doing.
    fn open_chooser(
        &mut self,
        media: SaveMedia,
        title: String,
        library: Option<LibraryKey>,
        fx: &mut Vec<CollectionSaveEffect>,
    ) {
        let Some(authority) = self.authority() else {
            return;
        };
        let layer = self.mint();
        let effect = self.mint();
        fx.push(CollectionSaveEffect::ListDestinations {
            op: effect,
            authority,
            item_key: media.item_key(),
        });
        self.chooser = Some(Chooser {
            layer,
            media,
            title,
            library,
            state: ChooserState::Loading,
            pending: Some(effect),
            destinations: Vec::new(),
            listed: Vec::new(),
            selected: None,
            page: 0,
            name: String::new(),
        });
        self.visible = Some(layer);
    }

    fn dismiss(&mut self, layer: OpId) {
        if self.visible == Some(layer) {
            self.visible = None;
        }
        if self.chooser.as_ref().is_some_and(|c| c.layer == layer) {
            self.chooser = None;
        }
    }

    fn effect(
        &mut self,
        effect: OpId,
        result: SaveResult,
        fx: &mut Vec<CollectionSaveEffect>,
    ) {
        if self.chooser.as_ref().and_then(|c| c.pending) == Some(effect) {
            return self.listed(result);
        }
        let Some(op) = self
            .ops
            .iter()
            .find(|op| op.pending == Some(effect))
            .cloned()
        else {
            return;
        };
        match (op.state, result) {
            (
                LayerState::Creating,
                SaveResult::Created {
                    request,
                    destination,
                },
            ) => self.created(op, request, destination, fx),
            (LayerState::Creating, SaveResult::Failed { failure }) => self
                .settle(op.id, LayerState::CreationUncertain, |op| {
                    op.cause = Some(cause_of(failure))
                }),
            (
                LayerState::ReadingBeforeSave,
                SaveResult::Membership {
                    collection,
                    revision,
                    present,
                },
            ) => self.read_before_save(op, collection, revision, present, fx),
            (
                LayerState::ReadingBeforeSave,
                SaveResult::Failed {
                    failure: SaveFailure::Http { status: 404 },
                },
            ) => self.settle(
                op.id,
                LayerState::Settled {
                    outcome: SaveOutcome::Gone {
                        kind: WriteKind::Save,
                    },
                },
                |_| {},
            ),
            (LayerState::ReadingBeforeSave, SaveResult::Failed { failure }) => {
                self.settle(
                    op.id,
                    LayerState::NotSent {
                        reason: NotSentReason::ReadFailed,
                    },
                    |op| op.cause = Some(cause_of(failure)),
                )
            }
            (LayerState::Saving, SaveResult::Added { receipt }) => {
                self.added(op, receipt, fx)
            }
            (LayerState::Undoing, SaveResult::Removed { receipt }) => {
                self.removed(op, receipt, fx)
            }
            (
                state @ (LayerState::Saving | LayerState::Undoing),
                SaveResult::Failed { failure },
            ) => {
                let kind = if state == LayerState::Saving {
                    WriteKind::Save
                } else {
                    WriteKind::Undo
                };
                // D18: a 4xx is read back like any other failure.
                self.reads_back(op.id, kind, cause_of(failure), fx)
            }
            (
                LayerState::Reading { kind },
                SaveResult::Membership {
                    collection,
                    revision,
                    present,
                },
            ) => self.read_back(op, kind, collection, revision, present, fx),
            (
                LayerState::Reading { kind },
                SaveResult::Failed {
                    failure: SaveFailure::Http { status: 404 },
                },
            ) => self.settle(
                op.id,
                LayerState::Settled {
                    outcome: SaveOutcome::Gone { kind },
                },
                |op| op.grant = None,
            ),
            (LayerState::Reading { kind }, SaveResult::Failed { failure }) => {
                self.settle(op.id, LayerState::Unconfirmed { kind }, |op| {
                    op.cause = Some(cause_of(failure))
                })
            }
            // A result of the wrong shape answers nothing; keep waiting.
            _ => {}
        }
    }

    fn settle(
        &mut self,
        id: OpId,
        state: LayerState,
        then: impl FnOnce(&mut SaveOp),
    ) {
        if let Some(op) = self.op_mut(id) {
            op.state = state;
            op.pending = None;
            op.retrying = false;
            then(op);
        }
    }

    /// One listing window. A window over [`MAX_WINDOW`], or an explicit-items
    /// scope carrying any key but the title's, breaks I3 and fails the list.
    fn listed(&mut self, result: SaveResult) {
        let Some(binding) = self.binding.clone() else {
            return;
        };
        let Some(chooser) = self.chooser.as_mut() else {
            return;
        };
        let item_key = chooser.media.item_key();
        let window = match result {
            SaveResult::Destinations { destinations, more }
                if destinations.len() <= MAX_WINDOW
                    && destinations.iter().all(|d| match &d.media_scope {
                        MediaScope::Items { item_keys } => {
                            item_keys.iter().all(|key| *key == item_key)
                                && item_keys.len() <= 1
                        }
                        _ => true,
                    }) =>
            {
                Ok((destinations, more))
            }
            SaveResult::Failed { failure } => Err(cause_of(failure)),
            _ => Err(Cause::Unreadable),
        };
        let (destinations, more) = match window {
            Ok(window) => window,
            Err(cause) => {
                chooser.pending = None;
                chooser.destinations.clear();
                chooser.listed.clear();
                chooser.state = ChooserState::LoadFailed { cause };
                return;
            }
        };
        for destination in destinations {
            if chooser.listed.contains(&destination.key) {
                chooser.pending = None;
                chooser.destinations.clear();
                chooser.listed.clear();
                chooser.state = ChooserState::LoadFailed {
                    cause: Cause::ListChanged,
                };
                return;
            }
            chooser.listed.push(destination.key);
            if eligible(&destination, &binding, &chooser.media, chooser.library)
            {
                chooser.destinations.push(destination);
            }
        }
        if more {
            return;
        }
        chooser.pending = None;
        chooser.listed.clear();
        chooser.destinations.sort_by(|a, b| {
            a.title
                .to_lowercase()
                .cmp(&b.title.to_lowercase())
                .then_with(|| a.key.cmp(&b.key))
        });
        chooser.selected = None;
        chooser.page = 0;
        chooser.state = ChooserState::Choosing;
    }

    fn created(
        &mut self,
        op: SaveOp,
        request: RequestKey,
        destination: Destination,
        fx: &mut Vec<CollectionSaveEffect>,
    ) {
        let Some(binding) = self.binding.clone() else {
            return;
        };
        let answers =
            op.creation.as_ref().is_some_and(|c| c.request == request)
                && destination.owner_user.as_deref()
                    == Some(binding.authority.account.0.as_str());
        if !answers {
            return self.settle(op.id, LayerState::CreationUncertain, |op| {
                op.cause = Some(Cause::Mismatch)
            });
        }
        let changed = !(destination.private && destination.user_scope);
        let writable =
            !changed && eligible(&destination, &binding, &op.media, op.library);
        self.observe(destination.key, destination.revision);
        if let Some(op) = self.op_mut(op.id) {
            op.target = Some(Target {
                key: destination.key,
                title: destination.title.clone(),
            });
            if let Some(creation) = &mut op.creation {
                creation.changed = changed;
                creation.unwritable = !changed && !writable;
            }
            op.cause = (!writable).then_some(Cause::Changed);
        }
        if writable {
            self.read(op.id, LayerState::ReadingBeforeSave, fx);
        } else {
            // A replay may name a collection that changed since: nothing was
            // saved by this action, and membership cannot be inferred.
            self.read(
                op.id,
                LayerState::Reading {
                    kind: WriteKind::Save,
                },
                fx,
            );
        }
    }

    fn read_before_save(
        &mut self,
        op: SaveOp,
        collection: CollectionKey,
        revision: u64,
        present: bool,
        fx: &mut Vec<CollectionSaveEffect>,
    ) {
        let Some(target) = op.target.clone() else {
            return;
        };
        if collection != target.key {
            return self.settle(
                op.id,
                LayerState::NotSent {
                    reason: NotSentReason::ReadFailed,
                },
                |op| op.cause = Some(Cause::Unreadable),
            );
        }
        if self.stale(collection, revision) {
            return self.settle(
                op.id,
                LayerState::NotSent {
                    reason: NotSentReason::Stale,
                },
                |op| op.cause = Some(Cause::Changed),
            );
        }
        self.observe(collection, revision);
        if present {
            return self.settle(
                op.id,
                LayerState::Settled {
                    outcome: SaveOutcome::AlreadyPresent,
                },
                |op| op.cause = None,
            );
        }
        self.write(op.id, WriteKind::Save, collection, revision, fx);
    }

    /// Send `id`'s write at `revision`, the revision a read just observed.
    fn write(
        &mut self,
        id: OpId,
        kind: WriteKind,
        collection: CollectionKey,
        revision: u64,
        fx: &mut Vec<CollectionSaveEffect>,
    ) {
        let Some(authority) = self.authority() else {
            return;
        };
        let effect = self.mint();
        let Some(op) = self.op_mut(id) else {
            return;
        };
        op.state = match kind {
            WriteKind::Save => LayerState::Saving,
            WriteKind::Undo => LayerState::Undoing,
        };
        op.pending = Some(effect);
        op.expected = revision;
        op.grant = None;
        op.retrying = false;
        let media = op.media;
        fx.push(match kind {
            WriteKind::Save => CollectionSaveEffect::Add {
                op: effect,
                authority,
                collection,
                media,
                expected_revision: revision,
            },
            WriteKind::Undo => CollectionSaveEffect::Remove {
                op: effect,
                authority,
                collection,
                media,
                expected_revision: revision,
            },
        });
    }

    fn added(
        &mut self,
        op: SaveOp,
        receipt: AddReceipt,
        fx: &mut Vec<CollectionSaveEffect>,
    ) {
        let key = op.media.item_key();
        let expected = op.expected;
        let outcome = match receipt.items.as_slice() {
            [item] if item.item_key == key => Some(item.status),
            _ => None,
        }
        .filter(|_| {
            op.target
                .as_ref()
                .is_some_and(|t| t.key == receipt.collection)
        })
        .and_then(|status| match status {
            AddStatus::Added => (Some(receipt.revision)
                == expected.checked_add(1))
            .then_some(SaveOutcome::Added),
            // The live-collection pin path bumps the revision without adding.
            AddStatus::AlreadyPresent | AddStatus::DuplicateSkipped => {
                (receipt.revision == expected
                    || Some(receipt.revision) == expected.checked_add(1))
                .then_some(SaveOutcome::AlreadyPresent)
            }
            AddStatus::Unavailable => (receipt.revision == expected
                || Some(receipt.revision) == expected.checked_add(1))
            .then_some(SaveOutcome::Unavailable),
        });
        let Some(outcome) = outcome else {
            return self.reads_back(
                op.id,
                WriteKind::Save,
                Cause::Unreadable,
                fx,
            );
        };
        self.observe(receipt.collection, receipt.revision);
        let live = self.observed_revision(receipt.collection)
            == Some(receipt.revision);
        self.settle(op.id, LayerState::Settled { outcome }, |op| {
            op.cause = None;
            op.grant = (outcome == SaveOutcome::Added && live)
                .then_some(receipt.revision);
        });
    }

    fn removed(
        &mut self,
        op: SaveOp,
        receipt: RemoveReceipt,
        fx: &mut Vec<CollectionSaveEffect>,
    ) {
        let key = op.media.item_key();
        let expected = op.expected;
        let mut keys = receipt.removed.iter().chain(&receipt.missing);
        let only_ours =
            keys.next().is_some_and(|k| *k == key) && keys.next().is_none();
        let valid = only_ours
            && op
                .target
                .as_ref()
                .is_some_and(|t| t.key == receipt.collection)
            && (receipt.revision == expected
                || Some(receipt.revision) == expected.checked_add(1))
            && !self.stale(receipt.collection, receipt.revision);
        if !valid {
            return self.reads_back(
                op.id,
                WriteKind::Undo,
                Cause::Unreadable,
                fx,
            );
        }
        self.observe(receipt.collection, receipt.revision);
        self.settle(
            op.id,
            LayerState::Settled {
                outcome: SaveOutcome::Removed,
            },
            |op| op.cause = None,
        );
    }

    fn read_back(
        &mut self,
        op: SaveOp,
        kind: WriteKind,
        collection: CollectionKey,
        revision: u64,
        present: bool,
        fx: &mut Vec<CollectionSaveEffect>,
    ) {
        let matches = op.target.as_ref().is_some_and(|t| t.key == collection);
        if !matches {
            return self.settle(
                op.id,
                LayerState::Unconfirmed { kind },
                |op| op.cause = Some(Cause::Unreadable),
            );
        }
        if self.stale(collection, revision) {
            return self.settle(
                op.id,
                LayerState::Unconfirmed { kind },
                |op| op.cause = Some(Cause::Changed),
            );
        }
        self.observe(collection, revision);
        // A safe step writes only when the read shows the write is still
        // needed, at the revision it observed (D24).
        let needed = match kind {
            WriteKind::Save => !present,
            WriteKind::Undo => present,
        };
        if op.retrying && needed {
            return self.write(op.id, kind, collection, revision, fx);
        }
        let outcome = match (kind, present) {
            (_, true) => SaveOutcome::PresentAfterRead { kind },
            (WriteKind::Save, false) => SaveOutcome::AbsentAfterRead,
            (WriteKind::Undo, false) => SaveOutcome::Removed,
        };
        // A read that confirms a failure keeps the failed write's cause.
        let failed = needed;
        self.settle(op.id, LayerState::Settled { outcome }, |op| {
            if !failed {
                op.cause = None;
            }
            op.grant = None;
        });
    }

    fn restore(
        &mut self,
        slot: &str,
        bytes: &[u8],
        fx: &mut Vec<CollectionSaveEffect>,
    ) {
        let Some(binding) = self.binding.clone() else {
            return;
        };
        if slot != PERSIST_SLOT || self.restored {
            return;
        }
        self.restored = true;
        let Some(stored) = decode(bytes) else {
            return;
        };
        // The session epoch is process-local; account and server identify
        // the same signed-in user after a restart.
        if stored.account != binding.authority.account.0
            || stored.server != binding.authority.server.0
        {
            return;
        }
        // Each restored operation's outcome is unknown; it takes its safe
        // step at once (D24). A step that fails shows the failed outcome and
        // waits for the next Resumed.
        for record in stored.records {
            let id = self.mint();
            let state = match record.kind {
                RecordKind::Creation => LayerState::CreationUncertain,
                RecordKind::Save => LayerState::Unconfirmed {
                    kind: WriteKind::Save,
                },
                RecordKind::Undo => LayerState::Unconfirmed {
                    kind: WriteKind::Undo,
                },
            };
            let op = SaveOp {
                target: record.target,
                creation: record.creation.map(|(request, name)| Creation {
                    request,
                    name,
                    changed: false,
                    unwritable: false,
                }),
                ..SaveOp::new(
                    id,
                    record.media,
                    record.title,
                    record.library,
                    state,
                )
            };
            if self.ops.len() >= MAX_OPS {
                break;
            }
            self.ops.push(op);
            self.safe_step(id, fx);
        }
    }

    fn persisted_bytes(&self) -> Vec<u8> {
        let records: Vec<Record> =
            self.ops.iter().filter_map(SaveOp::record).collect();
        match &self.binding {
            Some(binding) if !records.is_empty() => {
                encode(&binding.authority, &records)
            }
            _ => Vec::new(),
        }
    }
}

fn undo_live(op: &SaveOp, observed: &[ObservedRevision]) -> bool {
    let Some(grant) = op.grant else {
        return false;
    };
    let highest = op.target.as_ref().and_then(|target| {
        observed
            .iter()
            .find(|entry| entry.collection == target.key)
            .map(|entry| entry.revision)
    });
    op.state
        == (LayerState::Settled {
            outcome: SaveOutcome::Added,
        })
        && highest == Some(grant)
}

// ---------------------------------------------------------------- rendering

fn action(
    kind: SaveActionKind,
    label: CopyText,
    short: CopyText,
    primary: bool,
) -> SaveAction {
    SaveAction {
        kind,
        label,
        short,
        availability: Availability::Enabled,
        primary,
    }
}

fn same(
    kind: SaveActionKind,
    key: &str,
    en: &str,
    primary: bool,
) -> SaveAction {
    action(kind, text(key, en), text(key, en), primary)
}

fn dismiss_action() -> SaveAction {
    same(
        SaveActionKind::Dismiss,
        "collection_save.action.close",
        "Close",
        false,
    )
}

fn try_again_action() -> SaveAction {
    same(
        SaveActionKind::TryAgain,
        "collection_save.action.try_again",
        "Try again",
        true,
    )
}

fn view_action(destination: &str) -> SaveAction {
    action(
        SaveActionKind::ViewCollection,
        text("collection_save.action.view", format!("View {destination}")),
        text("collection_save.action.view", "View collection"),
        false,
    )
}

fn change_action() -> SaveAction {
    same(
        SaveActionKind::ChangeDestination,
        "collection_save.action.change_destination",
        "Choose another collection",
        false,
    )
}

/// One status line, the same in both lengths (D24).
fn line(key: &str, en: impl Into<String>) -> StatusText {
    let en = en.into();
    status(key, &en, &en)
}

/// Which of the three outcomes `state` shows (D24).
fn phase(state: LayerState) -> SavePhase {
    match state {
        state if state.busy() => SavePhase::InProgress,
        LayerState::Settled {
            outcome:
                SaveOutcome::Added
                | SaveOutcome::AlreadyPresent
                | SaveOutcome::PresentAfterRead {
                    kind: WriteKind::Save,
                }
                | SaveOutcome::Removed,
        } => SavePhase::Done,
        _ => SavePhase::Failed,
    }
}

/// Whether `state` is about saving the title or removing it.
fn direction(state: LayerState) -> WriteKind {
    match state {
        LayerState::Undoing
        | LayerState::Reading {
            kind: WriteKind::Undo,
        }
        | LayerState::Unconfirmed {
            kind: WriteKind::Undo,
        }
        | LayerState::Settled {
            outcome:
                SaveOutcome::PresentAfterRead {
                    kind: WriteKind::Undo,
                }
                | SaveOutcome::Removed
                | SaveOutcome::Gone {
                    kind: WriteKind::Undo,
                },
        } => WriteKind::Undo,
        _ => WriteKind::Save,
    }
}

impl SaveOp {
    /// The collection's name: the destination, or the one being created.
    fn destination_name(&self) -> String {
        self.target
            .as_ref()
            .map(|target| target.title.clone())
            .or_else(|| self.creation.as_ref().map(|c| c.name.clone()))
            .unwrap_or_default()
    }

    /// Try again has a safe step here.
    fn retryable(&self) -> bool {
        match self.state {
            LayerState::Settled {
                outcome: SaveOutcome::Unavailable | SaveOutcome::Gone { .. },
            } => false,
            LayerState::Settled {
                outcome: SaveOutcome::AbsentAfterRead,
            }
            | LayerState::NotSent { .. } => self.fresh_save_allowed(),
            state => phase(state) == SavePhase::Failed,
        }
    }
}

fn op_status(op: &SaveOp) -> StatusText {
    let to = op.destination_name();
    match (phase(op.state), direction(op.state)) {
        (SavePhase::InProgress, WriteKind::Save) => {
            line("collection_save.status.saving", format!("Saving to {to}…"))
        }
        (SavePhase::InProgress, WriteKind::Undo) => line(
            "collection_save.status.removing",
            format!("Removing from {to}…"),
        ),
        (SavePhase::Done, WriteKind::Save) => {
            line("collection_save.status.saved", format!("Saved to {to}"))
        }
        (SavePhase::Done, WriteKind::Undo) => line(
            "collection_save.status.removed",
            format!("Removed from {to}"),
        ),
        (SavePhase::Failed, WriteKind::Save) => line(
            "collection_save.status.save_failed",
            format!("Couldn't save to {to}"),
        ),
        (SavePhase::Failed, WriteKind::Undo) => line(
            "collection_save.status.remove_failed",
            format!("Couldn't remove from {to}"),
        ),
    }
}

fn reason(cause: Cause) -> CopyText {
    match cause {
        Cause::Offline => {
            text("collection_save.reason.offline", "No connection.")
        }
        Cause::Refused => {
            text("collection_save.reason.refused", "The server refused it.")
        }
        Cause::ServerError => {
            text("collection_save.reason.server", "The server had a problem.")
        }
        Cause::Changed => {
            text("collection_save.reason.changed", "The collection changed.")
        }
        Cause::Unreadable => text(
            "collection_save.reason.unreadable",
            "The server's reply couldn't be read.",
        ),
        Cause::Mismatch => text(
            "collection_save.reason.mismatch",
            "The server's reply didn't match.",
        ),
        Cause::ListChanged => text(
            "collection_save.reason.list_changed",
            "The list changed while loading.",
        ),
    }
}

/// A failed operation's one reason line.
fn op_reason(op: &SaveOp) -> Option<CopyText> {
    match op.state {
        LayerState::Settled {
            outcome: SaveOutcome::Unavailable,
        } => Some(text(
            "collection_save.reason.unavailable",
            "This title can't be added to collections.",
        )),
        LayerState::Settled {
            outcome: SaveOutcome::Gone { .. },
        } => Some(text(
            "collection_save.reason.gone",
            "The collection no longer exists.",
        )),
        LayerState::Settled {
            outcome: SaveOutcome::AbsentAfterRead,
        } if !op.fresh_save_allowed() => Some(reason(Cause::Changed)),
        state if phase(state) == SavePhase::Failed => op.cause.map(reason),
        _ => None,
    }
}

/// What the user sees of `op`'s outcome: its status and reason keys.
fn seen(op: &SaveOp) -> Seen {
    (op_status(op).key, op_reason(op).map(|reason| reason.key))
}

/// The notice line: it names the title, since no layer is on screen.
fn notice_text(op: &SaveOp) -> CopyText {
    let (title, to) = (&op.title, op.destination_name());
    match (phase(op.state), direction(op.state)) {
        (SavePhase::Failed, WriteKind::Save) => text(
            "collection_save.notice.save_failed",
            format!("Couldn't save {title} to {to}"),
        ),
        (SavePhase::Failed, WriteKind::Undo) => text(
            "collection_save.notice.remove_failed",
            format!("Couldn't remove {title} from {to}"),
        ),
        (_, WriteKind::Save) => text(
            "collection_save.notice.saved",
            format!("Saved {title} to {to}"),
        ),
        (_, WriteKind::Undo) => text(
            "collection_save.notice.removed",
            format!("Removed {title} from {to}"),
        ),
    }
}

impl CollectionSave {
    fn render_layer(&self, id: OpId) -> Option<SaveLayer> {
        if let Some(chooser) = self.chooser.as_ref().filter(|c| c.layer == id) {
            return Some(self.render_chooser(chooser));
        }
        self.ops
            .iter()
            .find(|op| op.id == id)
            .map(|op| self.render_op(op))
    }

    fn render_chooser(&self, chooser: &Chooser) -> SaveLayer {
        use SaveActionKind as K;
        let page_size = self.page_size;
        let total = chooser.destinations.len() as u32;
        let count = total.div_ceil(page_size).max(1);
        let start = (chooser.page * page_size) as usize;
        let selected_title = chooser
            .selected
            .and_then(|key| chooser.destinations.iter().find(|d| d.key == key))
            .map(|d| d.title.clone());
        let mut layer = SaveLayer {
            id: chooser.layer,
            operation: false,
            media: chooser.media,
            title: chooser.title.clone(),
            destination: None,
            destination_key: None,
            state: LayerState::Choosing,
            phase: None,
            busy: false,
            destinations: Vec::new(),
            page: None,
            name: None,
            status: None,
            notes: Vec::new(),
            actions: Vec::new(),
            focus: None,
        };
        match chooser.state {
            ChooserState::Loading => {
                layer.state = LayerState::Loading;
                layer.busy = true;
                layer.status = Some(line(
                    "collection_save.status.loading",
                    "Loading collections…",
                ));
            }
            ChooserState::TitleUnavailable => {
                layer.state = LayerState::TitleUnavailable;
                layer.title = String::from("Selected title");
                layer.status = Some(line(
                    "collection_save.status.title_unavailable",
                    "Title details aren't ready",
                ));
            }
            ChooserState::LoadFailed { cause } => {
                layer.state = LayerState::LoadFailed;
                layer.status = Some(line(
                    "collection_save.status.load_failed",
                    "Couldn't load collections",
                ));
                layer.notes.push(reason(cause));
                layer.actions.push(try_again_action());
                layer.focus = Some(SaveFocus::Action { kind: K::TryAgain });
            }
            ChooserState::Choosing => {
                layer.destination = selected_title.clone();
                layer.destination_key = chooser.selected;
                layer.page = Some(PageInfo {
                    index: chooser.page,
                    count,
                    total,
                });
                layer.destinations = chooser
                    .destinations
                    .iter()
                    .skip(start)
                    .take(page_size as usize)
                    .map(|d| {
                        let selected = chooser.selected == Some(d.key);
                        DestinationRow {
                            key: d.key,
                            title: d.title.clone(),
                            label: if selected {
                                format!("Selected · {}", d.title)
                            } else {
                                d.title.clone()
                            },
                            selected,
                            needs_check: self
                                .unresolved_op(chooser.media, d.key)
                                .is_some(),
                        }
                    })
                    .collect();
                layer.status = Some(if total == 0 {
                    line(
                        "collection_save.status.no_destinations",
                        "No collections yet",
                    )
                } else {
                    line("collection_save.status.choose", "Choose a collection")
                });
                if chooser.page > 0 {
                    layer.actions.push(same(
                        K::PreviousPage,
                        "collection_save.action.previous_page",
                        "Previous destinations",
                        false,
                    ));
                }
                if (chooser.page + 1) * page_size < total {
                    layer.actions.push(same(
                        K::NextPage,
                        "collection_save.action.next_page",
                        "More destinations",
                        false,
                    ));
                }
                if let Some(destination) = &selected_title {
                    layer.actions.push(action(
                        K::Submit,
                        text(
                            "collection_save.action.save_to",
                            format!("Save {} → {destination}", chooser.title),
                        ),
                        text("collection_save.action.save", "Save"),
                        true,
                    ));
                }
                layer.actions.push(same(
                    K::NewCollection,
                    "collection_save.action.new_collection",
                    "New collection",
                    total == 0,
                ));
                layer.focus = Some(
                    layer
                        .destinations
                        .first()
                        .map(|row| SaveFocus::Destination { key: row.key })
                        .unwrap_or(SaveFocus::Action {
                            kind: K::NewCollection,
                        }),
                );
            }
            ChooserState::Naming => {
                layer.state = LayerState::Naming;
                let error = name_error(&chooser.name);
                layer.notes.push(text(
                    "collection_save.note.new_collection",
                    "Private · Movies and series",
                ));
                if error.is_none() {
                    layer.actions.push(action(
                        K::CreateAndSave,
                        text(
                            "collection_save.action.create_and_save",
                            "Create collection and save",
                        ),
                        text(
                            "collection_save.action.create_and_save_short",
                            "Create and save",
                        ),
                        true,
                    ));
                }
                layer.actions.push(same(
                    K::CancelNewCollection,
                    "collection_save.action.cancel_new_collection",
                    "Back to collections",
                    false,
                ));
                layer.focus = Some(if error.is_none() {
                    SaveFocus::Action {
                        kind: K::CreateAndSave,
                    }
                } else {
                    SaveFocus::NameField
                });
                layer.name = Some(NameField {
                    value: chooser.name.clone(),
                    error,
                });
            }
        }
        layer.actions.push(dismiss_action());
        if layer.focus.is_none() {
            layer.focus = Some(SaveFocus::Action { kind: K::Dismiss });
        }
        layer
    }

    /// One of three outcomes (D24): in progress offers only Close; done
    /// offers Undo while it is live, View collection and another collection,
    /// or after a removal Save again and View collection; failed offers one
    /// reason and Try again when a safe step exists.
    fn render_op(&self, op: &SaveOp) -> SaveLayer {
        use SaveActionKind as K;
        let phase = phase(op.state);
        let destination = op.target.as_ref().map(|t| t.title.clone());
        let mut layer = SaveLayer {
            id: op.id,
            operation: true,
            media: op.media,
            title: op.title.clone(),
            destination: destination.clone(),
            destination_key: op.target.as_ref().map(|t| t.key),
            state: op.state,
            phase: Some(phase),
            busy: phase == SavePhase::InProgress,
            destinations: Vec::new(),
            page: None,
            name: None,
            status: Some(op_status(op)),
            notes: op_reason(op).into_iter().collect(),
            actions: Vec::new(),
            focus: Some(SaveFocus::Action { kind: K::Dismiss }),
        };
        match (phase, direction(op.state)) {
            (SavePhase::InProgress, _) => {}
            (SavePhase::Done, WriteKind::Save) => {
                if undo_live(op, &self.observed) {
                    layer.actions.push(action(
                        K::Undo,
                        text(
                            "collection_save.action.undo",
                            format!("Undo saving {}", op.title),
                        ),
                        text("collection_save.action.undo_short", "Undo"),
                        false,
                    ));
                }
                if let Some(destination) = &destination {
                    layer.actions.push(view_action(destination));
                }
                layer.actions.push(change_action());
            }
            (SavePhase::Done, WriteKind::Undo) => {
                if op.fresh_save_allowed() {
                    layer.actions.push(same(
                        K::SaveAgain,
                        "collection_save.action.save_again",
                        "Save again",
                        true,
                    ));
                }
                if let Some(destination) = &destination {
                    layer.actions.push(view_action(destination));
                }
            }
            (SavePhase::Failed, _) => {
                if op.retryable() {
                    layer.actions.push(try_again_action());
                    layer.focus = Some(SaveFocus::Action { kind: K::TryAgain });
                }
            }
        }
        layer.actions.push(dismiss_action());
        layer
    }

    fn render(&self) -> CollectionSaveView {
        let layer = self.visible.and_then(|id| self.render_layer(id));
        let recent = self
            .ops
            .iter()
            .rev()
            .map(|op| RecentSave {
                op: op.id,
                media: op.media,
                title: op.title.clone(),
                destination: op.target.as_ref().map(|t| t.title.clone()),
                destination_key: op.target.as_ref().map(|t| t.key),
                undoable: undo_live(op, &self.observed),
                state: op.state,
                phase: phase(op.state),
                status: op_status(op),
            })
            .collect();
        let mut observed = self.observed.clone();
        observed.sort_by_key(|entry| entry.collection);
        CollectionSaveView {
            layer,
            recent,
            observed,
            notice: self.notice.clone(),
        }
    }

    /// The notice (D24): an operation that reached done or failed while its
    /// layer was not visible sets it, newest wins, unless the user already
    /// saw that same outcome. It clears once its operation is reopened, back
    /// in progress, gone, or followed by a newer operation for the same
    /// title and collection.
    fn update_notice(&mut self, before: &[(OpId, SavePhase)]) {
        // An outcome on screen counts as seen.
        if let Some(id) = self.visible
            && let Some(op) = self.ops.iter_mut().find(|op| op.id == id)
            && phase(op.state) != SavePhase::InProgress
        {
            op.seen = Some(seen(op));
        }
        for op in &self.ops {
            let now = phase(op.state);
            let was = before
                .iter()
                .find(|(id, _)| *id == op.id)
                .map(|(_, phase)| *phase);
            if now != SavePhase::InProgress
                && was != Some(now)
                && self.visible != Some(op.id)
                && op.seen.as_ref() != Some(&seen(op))
            {
                self.notice = Some(SaveNotice {
                    op: op.id,
                    text: notice_text(op),
                    failed: now == SavePhase::Failed,
                });
            }
        }
        let Some(id) = self.notice.as_ref().map(|notice| notice.op) else {
            return;
        };
        let ops = &self.ops;
        let current = ops.iter().position(|op| op.id == id).is_some_and(|at| {
            let op = &ops[at];
            let key = op.target.as_ref().map(|t| t.key);
            let superseded = key.is_some()
                && ops[at + 1..].iter().any(|newer| {
                    newer.media == op.media
                        && newer.target.as_ref().map(|t| t.key) == key
                });
            phase(op.state) != SavePhase::InProgress
                && self.visible != Some(id)
                && !superseded
        });
        if !current {
            self.notice = None;
        }
    }
}

impl Controller for CollectionSave {
    type Event = CollectionSaveEvent;
    type Effect = CollectionSaveEffect;
    type View = CollectionSaveView;

    fn step(
        &mut self,
        event: CollectionSaveEvent,
        _now: Now,
    ) -> Step<CollectionSaveView, CollectionSaveEffect> {
        let mut fx = Vec::new();
        let before: Vec<(OpId, SavePhase)> =
            self.ops.iter().map(|op| (op.id, phase(op.state))).collect();
        match event {
            CollectionSaveEvent::Bind { binding } => self.bind(binding),
            CollectionSaveEvent::Open {
                media,
                title,
                library,
            } => self.open(media, title, library, &mut fx),
            CollectionSaveEvent::Reopen { op } => {
                if self.ops.iter().any(|o| o.id == op) {
                    self.visible = Some(op);
                    self.chooser = None;
                }
            }
            CollectionSaveEvent::Dismiss { layer } => self.dismiss(layer),
            CollectionSaveEvent::Choose { layer, destination } => {
                self.choose(layer, destination, &mut fx)
            }
            CollectionSaveEvent::NameChanged { layer, name } => {
                if let Some(chooser) = self
                    .chooser_at(layer)
                    .filter(|c| c.state == ChooserState::Naming)
                {
                    chooser.name = name;
                }
            }
            CollectionSaveEvent::CreateAndSave { layer, request } => {
                self.create(layer, request, &mut fx)
            }
            CollectionSaveEvent::Activate { layer, action } => {
                self.activate(layer, action, &mut fx)
            }
            CollectionSaveEvent::ObservedRevision {
                collection,
                revision,
            } => {
                if self.binding.is_some() {
                    self.observe(collection, revision)
                }
            }
            CollectionSaveEvent::Restored { slot, bytes } => {
                self.restore(&slot, &bytes, &mut fx)
            }
            CollectionSaveEvent::Resumed => self.resumed(&mut fx),
            CollectionSaveEvent::NoticeShown { op } => {
                if self.notice.as_ref().is_some_and(|notice| notice.op == op) {
                    self.notice = None;
                    if let Some(shown) = self.op_mut(op) {
                        shown.seen = Some(seen(shown));
                    }
                }
            }
            CollectionSaveEvent::Effect { op, result } => {
                self.effect(op, result, &mut fx)
            }
        }
        self.update_notice(&before);
        let persisted = self.persisted_bytes();
        if persisted != self.persisted {
            self.persisted = persisted.clone();
            fx.push(CollectionSaveEffect::Persist {
                slot: PERSIST_SLOT.to_owned(),
                bytes: persisted,
            });
        }
        let view = self.render();
        let changed = (view != self.view).then_some(view);
        if let Some(view) = &changed {
            self.view = view.clone();
            self.revision += 1;
        }
        Step {
            revision: self.revision,
            view: changed,
            effects: fx,
            wake_at_us: None,
        }
    }
}

// ---------------------------------------------------------------- persistence
//
// Version 1 layout, all integers little-endian:
//   magic "FXCS", u8 version, str account, str server, u8 count, records.
//   record: u8 kind (0 save, 1 undo, 2 creation), u8 media kind (0 movie,
//   1 series), 16 media id bytes, str title, opt library, opt target
//   (16 key bytes, str title), opt creation (16 request bytes, str name).
//   str: u32 length then UTF-8 bytes; opt: u8 0 or 1 then the value.

const MAGIC: &[u8; 4] = b"FXCS";
const VERSION: u8 = 1;
const MAX_TEXT: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordKind {
    Save,
    Undo,
    Creation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Record {
    kind: RecordKind,
    media: SaveMedia,
    title: String,
    library: Option<LibraryKey>,
    target: Option<Target>,
    creation: Option<(RequestKey, String)>,
}

#[derive(Debug)]
struct Stored {
    account: String,
    server: String,
    records: Vec<Record>,
}

fn put_text(out: &mut Vec<u8>, value: &str) {
    // Truncation must land on a character boundary to stay valid UTF-8.
    let mut end = value.len().min(MAX_TEXT);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    out.extend_from_slice(&(end as u32).to_le_bytes());
    out.extend_from_slice(&value.as_bytes()[..end]);
}

fn put_uuid(out: &mut Vec<u8>, id: &Uuid) {
    out.extend_from_slice(id.as_bytes());
}

fn encode(authority: &Authority, records: &[Record]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    put_text(&mut out, &authority.account.0);
    put_text(&mut out, &authority.server.0);
    out.push(records.len().min(MAX_OPS) as u8);
    for record in records.iter().take(MAX_OPS) {
        out.push(match record.kind {
            RecordKind::Save => 0,
            RecordKind::Undo => 1,
            RecordKind::Creation => 2,
        });
        out.push(match record.media.kind {
            SaveMediaKind::Movie => 0,
            SaveMediaKind::Series => 1,
        });
        put_uuid(&mut out, &record.media.id.0);
        put_text(&mut out, &record.title);
        match record.library {
            Some(library) => {
                out.push(1);
                put_uuid(&mut out, &library.0);
            }
            None => out.push(0),
        }
        match &record.target {
            Some(target) => {
                out.push(1);
                put_uuid(&mut out, &target.key.0);
                put_text(&mut out, &target.title);
            }
            None => out.push(0),
        }
        match &record.creation {
            Some((request, name)) => {
                out.push(1);
                put_uuid(&mut out, &request.0);
                put_text(&mut out, name);
            }
            None => out.push(0),
        }
    }
    out
}

struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.data.len() < n {
            return None;
        }
        let (head, rest) = self.data.split_at(n);
        self.data = rest;
        Some(head)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn flag(&mut self) -> Option<bool> {
        match self.byte()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    fn uuid(&mut self) -> Option<Uuid> {
        Uuid::from_slice(self.take(16)?).ok()
    }

    fn text(&mut self) -> Option<String> {
        let len = u32::from_le_bytes(self.take(4)?.try_into().ok()?) as usize;
        if len > MAX_TEXT {
            return None;
        }
        String::from_utf8(self.take(len)?.to_vec()).ok()
    }
}

/// Decode and validate stored bytes; `None` for anything malformed (I5).
fn decode(bytes: &[u8]) -> Option<Stored> {
    let mut reader = Reader { data: bytes };
    if reader.take(4)? != MAGIC || reader.byte()? != VERSION {
        return None;
    }
    let account = reader.text()?;
    let server = reader.text()?;
    let count = reader.byte()? as usize;
    if count > MAX_OPS {
        return None;
    }
    let mut records = Vec::new();
    for _ in 0..count {
        let kind = match reader.byte()? {
            0 => RecordKind::Save,
            1 => RecordKind::Undo,
            2 => RecordKind::Creation,
            _ => return None,
        };
        let media_kind = match reader.byte()? {
            0 => SaveMediaKind::Movie,
            1 => SaveMediaKind::Series,
            _ => return None,
        };
        let media = SaveMedia {
            kind: media_kind,
            id: MediaKey(reader.uuid()?),
        };
        let title = reader.text()?;
        let library = if reader.flag()? {
            Some(LibraryKey(reader.uuid()?))
        } else {
            None
        };
        let target = if reader.flag()? {
            Some(Target {
                key: CollectionKey(reader.uuid()?),
                title: reader.text()?,
            })
        } else {
            None
        };
        let creation = if reader.flag()? {
            Some((RequestKey(reader.uuid()?), reader.text()?))
        } else {
            None
        };
        let complete = match kind {
            RecordKind::Creation => creation
                .as_ref()
                .is_some_and(|(_, name)| name_error(name).is_none()),
            RecordKind::Save | RecordKind::Undo => target.is_some(),
        };
        if !complete {
            return None;
        }
        records.push(Record {
            kind,
            media,
            title,
            library,
            target,
            creation,
        });
    }
    if !reader.data.is_empty() {
        return None;
    }
    Some(Stored {
        account,
        server,
        records,
    })
}
