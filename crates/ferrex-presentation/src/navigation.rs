//! Navigation: logical history frames, caller tokens, return targets, the
//! playback layer, the Back policy and the restore envelope (user plan,
//! Phase 1; D14, D15, D17, S10).
//!
//! Rust keeps the logical half of navigation on every host: which frames are
//! stacked above a destination's root, which destination each frame shows
//! under, where each frame's viewport and focus were (per visit), which frame
//! a playback layer returns to, and which late results still count. Hosts keep
//! the visual half (I6): they map a [`NavEffect::Restore`] onto Iced scroll
//! ids, `LazyListState`, `FocusRequester` or TV focus, close their own modal
//! layers before sending Back, and report a frame's anchor at discrete
//! moments only: when they leave it ([`NavEvent::Open`],
//! [`NavEvent::SelectDestination`]), at a state save ([`NavEvent::Observe`])
//! and when Play is pressed ([`NavEvent::PlayStarted`]).
//!
//! Identity is minted here, never by the host: a [`FrameId`] per frame and a
//! [`VisitId`] per visit, so an equal surface opened again at the same depth
//! is a new visit, and a [`CallerToken`] names the frame an action was taken
//! on. Every late result (an open, a Play, a playback end, a state-save
//! anchor, a restore read) is dropped inside `step` unless its token, operation
//! and authority are still current (I2).
//!
//! The restore envelope is bytes the host stores (I5): the controller emits
//! [`NavEffect::Persist`] once the host has delivered [`NavEvent::Restored`],
//! and a restored stack is admitted only after the host has read which of its
//! items and collections still exist ([`NavEffect::ResolveRestore`], answered
//! by [`NavEvent::Effect`]).

use crate::collection_save::{CollectionKey, LibraryKey};
use crate::core::{Authority, Controller, MAX_WINDOW, Now, OpId, Step};
use crate::play_intent::MediaKey;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The form factor whose Back policy applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum FormFactor {
    /// Desktop with a pointer.
    Desktop,
    /// Desktop ten-foot (controller or remote).
    DesktopTenFoot,
    /// Android phone.
    Phone,
    /// Android TV.
    Tv,
}

/// A top-level destination. On TV, Home's children (a library grid, Search,
/// Collections, Channels, Account) are these destinations' roots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum NavDestination {
    /// Home.
    Home,
    /// Library browse.
    Libraries,
    /// Search.
    Search,
    /// Collections.
    Collections,
    /// Channels.
    Channels,
    /// Account and server.
    Account,
}

impl NavDestination {
    const ALL: [Self; 6] = [
        Self::Home,
        Self::Libraries,
        Self::Search,
        Self::Collections,
        Self::Channels,
        Self::Account,
    ];
}

/// The kind of a detail item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum ItemKind {
    /// A movie.
    Movie,
    /// A series.
    Series,
    /// A season.
    Season,
    /// An episode.
    Episode,
}

/// A detail item's logical identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ItemKey {
    /// Its kind.
    pub kind: ItemKind,
    /// Its identity.
    pub media: MediaKey,
    /// A season's series, for hosts that key seasons by both.
    pub series: Option<MediaKey>,
    /// Its library, when the host knows it. A frame whose library is no
    /// longer permitted is dropped ([`NavEvent::Permitted`]).
    pub library: Option<LibraryKey>,
}

/// What a frame shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum Surface {
    /// The destination's root surface: Home, a library grid, the
    /// collections directory, the search page, the channels or account root.
    Root,
    /// A detail page.
    Detail {
        /// Its item.
        item: ItemKey,
    },
    /// A collection's members.
    CollectionMembers {
        /// The collection.
        collection: CollectionKey,
    },
    /// Search results opened over the frame below (the desktop overlay); a
    /// result's detail opens above it, and Back from that detail returns here.
    Search,
    /// Settings and administration pages.
    Settings,
    /// The ten-foot shell's desktop editor, opened over the frame below.
    Editor,
}

/// A frame's identity, minted by the controller.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Default,
    Serialize,
    Deserialize,
)]
#[serde(transparent)]
pub struct FrameId(pub u64);

/// One visit of a frame, minted by the controller: opening an equal surface
/// again is a new visit.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Default,
    Serialize,
    Deserialize,
)]
#[serde(transparent)]
pub struct VisitId(pub u64);

#[cfg(feature = "uniffi")]
uniffi::custom_newtype!(FrameId, u64);
#[cfg(feature = "uniffi")]
uniffi::custom_newtype!(VisitId, u64);

/// Where a frame's viewport was (I6): a logical item plus host hints. The
/// host restores by `item` first, then by `index` and `offset` (pixels on
/// desktop, a lazy-list offset on Android).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ViewportAnchor {
    /// The first visible item's stable key; hosts restore by it first.
    pub item: Option<String>,
    /// The host's index hint, used when the item is gone.
    pub index: u32,
    /// The host's offset hint within that index.
    pub offset: u32,
}

/// One logical history frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct NavFrame {
    /// Identity.
    pub id: FrameId,
    /// This visit.
    pub visit: VisitId,
    /// The destination the header shows while this frame is on top. A
    /// collection opened from Home shows Collections, and Back returns to
    /// Home's frame (and Home) again.
    pub destination: NavDestination,
    /// What it shows.
    pub surface: Surface,
    /// Its viewport when the user left it.
    pub anchor: Option<ViewportAnchor>,
    /// Its focused item when the user left it (ten-foot desktop, TV).
    pub focus: Option<String>,
}

/// A series page's selected season and highlighted episode. Kept in the existing
/// viewport envelope, so restore and Back carry the same selection on every host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SeriesSelection {
    /// Selected season UUID (including season zero when explicitly selected).
    pub season: MediaKey,
    /// Episode highlighted and scrolled into view.
    pub episode: Option<MediaKey>,
}

/// Movement within a series. Parent and sibling movement never push child loops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum SeriesNavigation {
    /// Open a series, or change the season of the series already on top.
    Open,
    /// Go up: pop to the series if present, otherwise replace the child.
    Parent,
    /// Replace the episode, preserving its series-at-season caller.
    Sibling,
}

/// Read the series selection without exposing its storage encoding to hosts.
pub fn series_selection(frame: &NavFrame) -> Option<SeriesSelection> {
    let key = frame.anchor.as_ref()?.item.as_ref()?;
    let mut parts = key.strip_prefix("series-season:")?.split(':');
    let season = MediaKey(uuid::Uuid::parse_str(parts.next()?).ok()?);
    let episode = parts
        .next()
        .and_then(|id| uuid::Uuid::parse_str(id).ok())
        .map(MediaKey);
    Some(SeriesSelection { season, episode })
}

fn select_series(frame: &mut NavFrame, selection: SeriesSelection) {
    let mut anchor = frame.anchor.clone().unwrap_or(ViewportAnchor {
        item: None,
        index: 0,
        offset: 0,
    });
    anchor.item = Some(format!(
        "series-season:{}:{}",
        selection.season.0,
        selection
            .episode
            .map(|id| id.0.to_string())
            .unwrap_or_default()
    ));
    frame.anchor = Some(anchor);
}

/// Names the frame an action was taken on. An event carrying a token whose
/// frame, visit or epoch is no longer current is dropped (I2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CallerToken {
    /// The frame.
    pub frame: FrameId,
    /// Its visit.
    pub visit: VisitId,
    /// The session epoch it was taken under.
    pub epoch: u64,
}

/// Which Back the user pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum BackSource {
    /// System Back, Escape or the remote's Back.
    System,
    /// An on-screen Back affordance.
    Explicit,
}

/// Host layers Back considers before any frame. The host closes its own
/// modal layers (save chooser, keyboard, menus) before sending Back.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct BackContext {
    /// Diagnostics are open.
    pub diagnostics: bool,
    /// A connection-recovery surface is shown.
    pub recovery: bool,
}

/// What Back does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum BackAction {
    /// Close diagnostics.
    CloseDiagnostics,
    /// Stop (or cancel the launch of) playback and return to the frame where
    /// Play was pressed.
    ClosePlayback,
    /// Return to the frame below.
    PopFrame,
    /// Go to Home's root.
    ReturnHome,
    /// Nothing happens.
    StayOnSurface,
    /// The app exits.
    ExitApp,
}

/// The Back policy (D14), the one rule every host applies.
///
/// Diagnostics close first, then playback, then the top frame. At a root
/// other than Home, system Back goes Home on every form factor; an on-screen
/// Back goes Home on TV, as its remote's Back does there, and stays elsewhere
/// (the desktop header's Back). At Home, system Back exits on Android and does
/// nothing on desktop. On a connection-recovery surface the phone exits and
/// the other form factors keep the surface.
pub fn back_action(
    form: FormFactor,
    source: BackSource,
    context: BackContext,
    playback: bool,
    depth: usize,
    destination: NavDestination,
) -> BackAction {
    let android = matches!(form, FormFactor::Phone | FormFactor::Tv);
    if context.diagnostics {
        BackAction::CloseDiagnostics
    } else if context.recovery {
        if form == FormFactor::Phone && source == BackSource::System {
            BackAction::ExitApp
        } else {
            BackAction::StayOnSurface
        }
    } else if playback {
        BackAction::ClosePlayback
    } else if depth > 1 {
        BackAction::PopFrame
    } else if source == BackSource::Explicit && form != FormFactor::Tv {
        BackAction::StayOnSurface
    } else if destination != NavDestination::Home {
        BackAction::ReturnHome
    } else if android && source == BackSource::System {
        BackAction::ExitApp
    } else {
        BackAction::StayOnSurface
    }
}

/// Where restoring a stored stack stands.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum RestoreState {
    /// Nothing is being restored.
    #[default]
    Idle,
    /// A stored stack waits for the host's reads; the fresh stack is shown.
    Resolving,
    /// The reads failed; the stored stack waits for [`NavEvent::RetryRestore`].
    Failed,
}

/// Work for the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum NavEffect {
    /// Show `frame` (the view's top) and map its anchor and focus onto the
    /// host's own scroll and focus state. No anchor means a fresh visit:
    /// start at the top.
    Restore {
        /// The frame now on top.
        frame: FrameId,
        /// Where its viewport was.
        anchor: Option<ViewportAnchor>,
        /// Its focused item.
        focus: Option<String>,
    },
    /// Stop the playback layer `op`, or cancel its launch if the player is
    /// not installed yet.
    StopPlayback {
        /// The layer.
        op: OpId,
    },
    /// Close diagnostics.
    CloseDiagnostics,
    /// Exit the app.
    ExitApp,
    /// Read which of these items and collections still exist for
    /// `authority`; report [`NavResult::Resolved`] or [`NavResult::Failed`].
    ResolveRestore {
        /// Operation to report back.
        op: OpId,
        /// Authority to read under.
        authority: Authority,
        /// The detail items the stack holds (at most [`MAX_FRAMES`]).
        items: Vec<ItemKey>,
        /// The collections the stack holds (at most [`MAX_FRAMES`]).
        collections: Vec<CollectionKey>,
    },
    /// Store these bytes for `slot`, replacing what was stored. Empty bytes
    /// mean nothing is stored.
    Persist {
        /// The slot.
        slot: String,
        /// The bytes.
        bytes: Vec<u8>,
    },
}

/// An effect's result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum NavResult {
    /// The reads finished; these items and collections no longer exist or
    /// are no longer visible to the account.
    Resolved {
        /// Items that are gone.
        missing_items: Vec<ItemKey>,
        /// Collections that are gone.
        missing_collections: Vec<CollectionKey>,
    },
    /// A read failed; nothing can be concluded.
    Failed,
}

/// Events the navigation controller accepts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum NavEvent {
    /// The signed-in account, server or session, or none. Another account or
    /// server starts over at Home. A new epoch of the same one keeps the
    /// frames and drops the playback layer, so its late end is dropped; a
    /// corpus change keeps both and reads back which items still exist.
    Bind {
        /// The authority, or none when signed out.
        authority: Option<Authority>,
    },
    /// The libraries the account may see (at most [`MAX_WINDOW`]; a longer
    /// list is refused). Frames whose item is in another library are dropped.
    Permitted {
        /// The permitted libraries.
        libraries: Vec<LibraryKey>,
    },
    /// Bytes the host stored for `slot`, delivered once after each Bind that
    /// changes the account or server; empty bytes when nothing is stored.
    /// Nothing is persisted before this arrives.
    Restored {
        /// The slot.
        slot: String,
        /// The stored bytes.
        bytes: Vec<u8>,
    },
    /// Read the stored stack's items again after [`NavResult::Failed`].
    RetryRestore,
    /// A top-level destination was chosen. Frames above the new root are
    /// dropped, so a later Back cannot land on another destination's frame;
    /// each destination's root keeps its last anchor.
    SelectDestination {
        /// The destination.
        destination: NavDestination,
        /// The current frame's viewport as the user left it.
        anchor: Option<ViewportAnchor>,
        /// The current frame's focused item.
        focus: Option<String>,
    },
    /// A surface opened above the frame named by `caller`. Dropped unless that
    /// frame is still on top (a late open after Back opens nothing). An open
    /// while playing stops the playback layer first.
    Open {
        /// The frame the user acted on.
        caller: CallerToken,
        /// What opened.
        surface: Surface,
        /// The destination it shows under; none keeps the caller's.
        destination: Option<NavDestination>,
        /// The caller's viewport as the user left it.
        anchor: Option<ViewportAnchor>,
        /// The caller's focused item.
        focus: Option<String>,
    },
    /// Navigate a series, its parent or a sibling episode under one shared policy.
    SeriesNavigate {
        /// The current frame's token; late movements are dropped.
        caller: CallerToken,
        /// The series (must have kind Series).
        series: ItemKey,
        /// Selected season and episode.
        selection: SeriesSelection,
        /// Open, go up, or replace a sibling.
        action: SeriesNavigation,
    },
    /// A state save: the viewport and focus of the frame named by `caller`.
    Observe {
        /// The frame.
        caller: CallerToken,
        /// Its viewport.
        anchor: Option<ViewportAnchor>,
        /// Its focused item.
        focus: Option<String>,
    },
    /// The host surface `frame` showed has ended on its own (a search session
    /// was replaced, a collection was deleted). The frame is dropped, so Back
    /// skips it; the root is never dropped.
    Expire {
        /// The frame.
        frame: FrameId,
    },
    /// Playback was admitted from the frame named by `caller` (D15), before
    /// the player is installed. It opens a playback layer over that frame;
    /// while the layer is open a further Play keeps the first caller.
    PlayStarted {
        /// The frame where Play was pressed.
        caller: CallerToken,
        /// That frame's viewport.
        anchor: Option<ViewportAnchor>,
        /// That frame's focused item.
        focus: Option<String>,
    },
    /// The playback layer `op` ended (Stop, end of file, an exit, a refused or
    /// failed launch). Dropped unless `op` is the open layer (I2): an end is
    /// consumed once.
    PlaybackEnded {
        /// The layer.
        op: OpId,
    },
    /// The user pressed Back.
    Back {
        /// Which Back.
        source: BackSource,
        /// Host layers to consider first.
        context: BackContext,
        /// The top frame's viewport as the user left it; a root leaving for
        /// Home keeps it for its next visit.
        anchor: Option<ViewportAnchor>,
        /// The top frame's focused item.
        focus: Option<String>,
    },
    /// The user pressed Home, or the player asked for Home after it stopped.
    Home {
        /// The top frame's viewport as the user left it.
        anchor: Option<ViewportAnchor>,
        /// The top frame's focused item.
        focus: Option<String>,
    },
    /// An effect finished. Dropped unless `op` is still awaited under the
    /// current authority (I2).
    Effect {
        /// The effect's operation.
        op: OpId,
        /// Its result.
        result: NavResult,
    },
}

/// The live stack bound.
pub const MAX_FRAMES: usize = 64;
/// The most frames the restore envelope keeps: the root and the newest above it.
pub const MAX_PERSISTED_FRAMES: usize = 16;
/// The longest anchor item or focus key, in bytes; a longer one is dropped.
pub const MAX_KEY_BYTES: usize = 1024;
/// The slot the restore envelope is stored in.
pub const PERSIST_SLOT: &str = "navigation.frames";

/// What the host renders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct NavView {
    /// The destination shown: the top frame's.
    pub destination: NavDestination,
    /// The frame on top.
    pub top: NavFrame,
    /// The frame Back returns to, for a "Back to" label or a surface drawn
    /// under an overlay.
    pub below: Option<NavFrame>,
    /// Frames from the root to the top, inclusive.
    pub depth: u32,
    /// The token for actions taken on the top frame.
    pub caller: CallerToken,
    /// The open playback layer, over the top frame.
    pub playback: Option<OpId>,
    /// What system Back would do, without diagnostics or recovery.
    pub system_back: BackAction,
    /// What an on-screen Back would do.
    pub explicit_back: BackAction,
    /// Where restoring a stored stack stands.
    pub restore: RestoreState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layer {
    op: OpId,
    caller: CallerToken,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RootMemory {
    destination: NavDestination,
    anchor: Option<ViewportAnchor>,
    focus: Option<String>,
}

/// A stored stack, decoded and checked.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stored {
    /// The highest frame or visit identity the storing process minted,
    /// closed frames included; identities minted after a restore start above
    /// it, so host state kept per frame never passes to another frame.
    high: u64,
    roots: Vec<RootMemory>,
    frames: Vec<NavFrame>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Resolve {
    /// A stored stack waits to be admitted.
    Candidate { stored: Stored, op: Option<OpId> },
    /// The live stack is checked after a corpus change.
    Live { op: OpId },
}

/// The navigation controller.
#[derive(Debug)]
pub struct Navigation {
    form: FormFactor,
    authority: Option<Authority>,
    permitted: Option<Vec<LibraryKey>>,
    frames: Vec<NavFrame>,
    roots: Vec<RootMemory>,
    playback: Option<Layer>,
    resolve: Option<Resolve>,
    restored: bool,
    persisted: Vec<u8>,
    next_id: u64,
    /// The highest frame or visit identity minted, here or by a stored
    /// process; stored with the stack.
    frame_high: u64,
    revision: u64,
    view: Option<NavView>,
}

fn bounded_key(key: Option<String>) -> Option<String> {
    key.filter(|key| !key.is_empty() && key.len() <= MAX_KEY_BYTES)
}

fn bounded_anchor(anchor: Option<ViewportAnchor>) -> Option<ViewportAnchor> {
    anchor.map(|anchor| ViewportAnchor {
        item: bounded_key(anchor.item),
        ..anchor
    })
}

fn same_identity(a: &Option<Authority>, b: &Option<Authority>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.account == b.account && a.server == b.server,
        (None, None) => true,
        _ => false,
    }
}

impl Navigation {
    /// A controller at Home for `form`.
    pub fn new(form: FormFactor) -> Self {
        let mut nav = Self {
            form,
            authority: None,
            permitted: None,
            frames: Vec::new(),
            roots: Vec::new(),
            playback: None,
            resolve: None,
            restored: false,
            persisted: Vec::new(),
            next_id: 0,
            frame_high: 0,
            revision: 0,
            view: None,
        };
        nav.reset(NavDestination::Home);
        nav
    }

    fn mint(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn frame(
        &mut self,
        destination: NavDestination,
        surface: Surface,
    ) -> NavFrame {
        let frame = NavFrame {
            id: FrameId(self.mint()),
            visit: VisitId(self.mint()),
            destination,
            surface,
            anchor: None,
            focus: None,
        };
        self.frame_high = frame.visit.0;
        frame
    }

    /// Remember the current root's anchor, then start `destination` at a new
    /// root visit carrying that destination's remembered anchor.
    fn reset(&mut self, destination: NavDestination) {
        if let Some(root) = self.frames.first() {
            let memory = RootMemory {
                destination: root.destination,
                anchor: root.anchor.clone(),
                focus: root.focus.clone(),
            };
            self.roots.retain(|r| r.destination != memory.destination);
            self.roots.push(memory);
        }
        let mut root = self.frame(destination, Surface::Root);
        if let Some(memory) =
            self.roots.iter().find(|r| r.destination == destination)
        {
            root.anchor = memory.anchor.clone();
            root.focus = memory.focus.clone();
        }
        self.frames = vec![root];
    }

    fn epoch(&self) -> u64 {
        self.authority
            .as_ref()
            .map_or(0, |authority| authority.epoch)
    }

    fn top(&self) -> &NavFrame {
        self.frames.last().expect("navigation keeps a root frame")
    }

    fn token(&self, frame: &NavFrame) -> CallerToken {
        CallerToken {
            frame: frame.id,
            visit: frame.visit,
            epoch: self.epoch(),
        }
    }

    fn restore_top(&self, effects: &mut Vec<NavEffect>) {
        let top = self.top();
        effects.push(NavEffect::Restore {
            frame: top.id,
            anchor: top.anchor.clone(),
            focus: top.focus.clone(),
        });
    }

    fn stop_playback(&mut self, effects: &mut Vec<NavEffect>) {
        if let Some(layer) = self.playback.take() {
            effects.push(NavEffect::StopPlayback { op: layer.op });
        }
    }

    fn current(&self, caller: &CallerToken) -> bool {
        *caller == self.token(self.top())
    }

    /// Record where the top frame was left.
    fn leave_top(
        &mut self,
        anchor: Option<ViewportAnchor>,
        focus: Option<String>,
    ) {
        let top = self.frames.last_mut().expect("a root frame");
        let selection = series_selection(top);
        top.anchor = bounded_anchor(anchor);
        if let Some(selection) = selection {
            select_series(top, selection);
        }
        top.focus = bounded_key(focus);
    }

    /// A user navigation abandons a stored stack that is not admitted yet.
    fn abandon_candidate(&mut self) {
        if matches!(self.resolve, Some(Resolve::Candidate { .. })) {
            self.resolve = None;
        }
    }

    fn admitted(&self, frame: &NavFrame) -> bool {
        match (&self.permitted, frame.surface) {
            (Some(permitted), Surface::Detail { item }) => item
                .library
                .is_none_or(|library| permitted.contains(&library)),
            _ => true,
        }
    }

    /// Drop every frame above the root that `keep` refuses. When the top
    /// changed, the new top is restored; while playing, the layer returns to
    /// the new top instead when it ends.
    fn retain_frames(
        &mut self,
        keep: impl Fn(&Self, &NavFrame) -> bool,
        effects: &mut Vec<NavEffect>,
    ) {
        let top = self.top().id;
        let kept: Vec<NavFrame> = self
            .frames
            .iter()
            .enumerate()
            .filter(|(index, frame)| *index == 0 || keep(self, frame))
            .map(|(_, frame)| frame.clone())
            .collect();
        self.frames = kept;
        if self.top().id != top {
            let caller = self.token(self.top());
            match &mut self.playback {
                Some(layer) => layer.caller = caller,
                None => self.restore_top(effects),
            }
        }
    }

    fn resolve_effect(
        &mut self,
        frames: &[NavFrame],
        effects: &mut Vec<NavEffect>,
    ) -> Option<OpId> {
        let authority = self.authority.clone()?;
        let mut items: Vec<ItemKey> = Vec::new();
        let mut collections: Vec<CollectionKey> = Vec::new();
        for frame in frames {
            match frame.surface {
                Surface::Detail { item } if !items.contains(&item) => {
                    items.push(item)
                }
                Surface::CollectionMembers { collection }
                    if !collections.contains(&collection) =>
                {
                    collections.push(collection)
                }
                _ => {}
            }
        }
        let op = OpId(self.mint());
        effects.push(NavEffect::ResolveRestore {
            op,
            authority,
            items,
            collections,
        });
        Some(op)
    }

    fn resolve_candidate(&mut self, effects: &mut Vec<NavEffect>) {
        let Some(Resolve::Candidate { stored, .. }) = self.resolve.clone()
        else {
            return;
        };
        let op = self.resolve_effect(&stored.frames, effects);
        self.resolve = Some(Resolve::Candidate { stored, op });
    }

    fn bind(
        &mut self,
        authority: Option<Authority>,
        effects: &mut Vec<NavEffect>,
    ) {
        if self.authority == authority {
            return;
        }
        let identity = same_identity(&self.authority, &authority);
        let epoch = self.authority.as_ref().map(|a| a.epoch)
            != authority.as_ref().map(|a| a.epoch);
        let corpus = self.authority.as_ref().map(|a| a.corpus_revision)
            != authority.as_ref().map(|a| a.corpus_revision);
        if !identity {
            self.authority = authority;
            self.playback = None;
            self.resolve = None;
            self.permitted = None;
            self.restored = false;
            self.roots.clear();
            self.frames.clear();
            self.reset(NavDestination::Home);
            self.restore_top(effects);
            return;
        }
        self.authority = authority;
        // An epoch change leaves no layer whose end could land; a corpus
        // change alone keeps playback (a library scan is not a new session).
        if epoch {
            self.playback = None;
        }
        // A read under the old authority no longer answers anything: a stored
        // stack is read again, and a corpus change checks the live stack.
        let candidate = matches!(self.resolve, Some(Resolve::Candidate { .. }));
        let live = matches!(self.resolve, Some(Resolve::Live { .. }));
        if candidate {
            self.resolve_candidate(effects);
        } else if corpus || live {
            let frames = self.frames.clone();
            self.resolve = self
                .resolve_effect(&frames, effects)
                .map(|op| Resolve::Live { op });
        }
    }

    fn restore_stored(
        &mut self,
        slot: String,
        bytes: Vec<u8>,
        effects: &mut Vec<NavEffect>,
    ) {
        if slot != PERSIST_SLOT || self.restored {
            return;
        }
        let Some(authority) = self.authority.clone() else {
            return;
        };
        self.restored = true;
        // A stack stored before is not admitted over a live playback layer.
        let Some(stored) =
            decode(&bytes, &authority).filter(|_| self.playback.is_none())
        else {
            return;
        };
        self.next_id = self.next_id.max(stored.high);
        self.frame_high = self.frame_high.max(stored.high);
        self.resolve = Some(Resolve::Candidate { stored, op: None });
        self.resolve_candidate(effects);
    }

    fn effect(
        &mut self,
        op: OpId,
        result: NavResult,
        effects: &mut Vec<NavEffect>,
    ) {
        let missing = match result {
            NavResult::Resolved {
                missing_items,
                missing_collections,
            } => Some((missing_items, missing_collections)),
            NavResult::Failed => None,
        };
        let gone = |missing: &(Vec<ItemKey>, Vec<CollectionKey>),
                    frame: &NavFrame| match frame.surface {
            Surface::Detail { item } => missing.0.contains(&item),
            Surface::CollectionMembers { collection } => {
                missing.1.contains(&collection)
            }
            _ => false,
        };
        match self.resolve.clone() {
            Some(Resolve::Candidate {
                stored,
                op: Some(awaited),
            }) if awaited == op => match missing {
                Some(missing) => {
                    self.resolve = None;
                    self.roots = stored.roots;
                    self.frames = stored
                        .frames
                        .into_iter()
                        .enumerate()
                        .filter(|(index, frame)| {
                            *index == 0
                                || (!gone(&missing, frame)
                                    && self.admitted(frame))
                        })
                        .map(|(_, frame)| frame)
                        .collect();
                    self.restore_top(effects);
                }
                None => {
                    self.resolve = Some(Resolve::Candidate { stored, op: None })
                }
            },
            Some(Resolve::Live { op: awaited }) if awaited == op => {
                self.resolve = None;
                if let Some(missing) = missing {
                    self.retain_frames(|_, f| !gone(&missing, f), effects);
                }
            }
            _ => {}
        }
    }

    fn snapshot(&self) -> NavView {
        let top = self.top().clone();
        let depth = self.frames.len();
        let playback = self.playback.is_some();
        let back = |source| {
            back_action(
                self.form,
                source,
                BackContext::default(),
                playback,
                depth,
                top.destination,
            )
        };
        NavView {
            destination: top.destination,
            caller: self.token(&top),
            below: depth
                .checked_sub(2)
                .and_then(|index| self.frames.get(index))
                .cloned(),
            depth: depth as u32,
            playback: self.playback.map(|layer| layer.op),
            system_back: back(BackSource::System),
            explicit_back: back(BackSource::Explicit),
            restore: match &self.resolve {
                Some(Resolve::Candidate { op: Some(_), .. }) => {
                    RestoreState::Resolving
                }
                Some(Resolve::Candidate { op: None, .. }) => {
                    RestoreState::Failed
                }
                _ => RestoreState::Idle,
            },
            top,
        }
    }

    fn back(
        &mut self,
        source: BackSource,
        context: BackContext,
        effects: &mut Vec<NavEffect>,
    ) {
        match back_action(
            self.form,
            source,
            context,
            self.playback.is_some(),
            self.frames.len(),
            self.top().destination,
        ) {
            BackAction::CloseDiagnostics => {
                effects.push(NavEffect::CloseDiagnostics)
            }
            BackAction::ClosePlayback => {
                self.stop_playback(effects);
                self.restore_top(effects);
            }
            BackAction::PopFrame => {
                self.abandon_candidate();
                self.frames.pop();
                self.restore_top(effects);
            }
            BackAction::ReturnHome => {
                self.abandon_candidate();
                self.reset(NavDestination::Home);
                self.restore_top(effects);
            }
            BackAction::ExitApp => effects.push(NavEffect::ExitApp),
            BackAction::StayOnSurface => {}
        }
    }

    /// The bytes to store, or `None` while nothing may be persisted: before
    /// the host delivered `Restored`, or while a stored stack waits.
    fn persist_bytes(&self) -> Option<Vec<u8>> {
        if !self.restored
            || matches!(self.resolve, Some(Resolve::Candidate { .. }))
        {
            return None;
        }
        let authority = self.authority.as_ref()?;
        Some(encode(
            authority,
            self.frame_high,
            &self.roots,
            &self.frames,
        ))
    }
}

impl Controller for Navigation {
    type Event = NavEvent;
    type Effect = NavEffect;
    type View = NavView;

    fn step(&mut self, event: NavEvent, _now: Now) -> Step<NavView, NavEffect> {
        let mut effects = Vec::new();
        let signed_in = self.authority.is_some();
        match event {
            NavEvent::Bind { authority } => self.bind(authority, &mut effects),
            NavEvent::Permitted { libraries } => {
                if libraries.len() <= MAX_WINDOW {
                    self.permitted = Some(libraries);
                    self.retain_frames(|nav, f| nav.admitted(f), &mut effects);
                }
            }
            NavEvent::Restored { slot, bytes } => {
                self.restore_stored(slot, bytes, &mut effects)
            }
            NavEvent::RetryRestore => {
                if matches!(
                    self.resolve,
                    Some(Resolve::Candidate { op: None, .. })
                ) {
                    self.resolve_candidate(&mut effects);
                }
            }
            NavEvent::SelectDestination {
                destination,
                anchor,
                focus,
            } => {
                self.abandon_candidate();
                if self.playback.is_none() {
                    self.leave_top(anchor, focus);
                }
                self.stop_playback(&mut effects);
                if destination != self.top().destination
                    || self.frames.len() > 1
                {
                    self.reset(destination);
                    self.restore_top(&mut effects);
                }
            }
            NavEvent::Open {
                caller,
                surface,
                destination,
                anchor,
                focus,
            } => {
                if self.current(&caller) && self.top().surface != surface {
                    self.abandon_candidate();
                    // Explicit navigation abandons the playback layer; the
                    // frame keeps the anchor it had when Play was pressed.
                    if self.playback.is_none() {
                        self.leave_top(anchor, focus);
                    }
                    self.stop_playback(&mut effects);
                    let destination =
                        destination.unwrap_or(self.top().destination);
                    let frame = self.frame(destination, surface);
                    self.frames.push(frame);
                    while self.frames.len() > MAX_FRAMES {
                        // Keep the root; drop the oldest frame above it.
                        self.frames.remove(1);
                    }
                    self.restore_top(&mut effects);
                }
            }
            NavEvent::SeriesNavigate {
                caller,
                series,
                selection,
                action,
            } => {
                if self.current(&caller) && series.kind == ItemKind::Series {
                    self.abandon_candidate();
                    self.stop_playback(&mut effects);
                    let surface = Surface::Detail { item: series };
                    let existing = self.frames.iter().rposition(|frame| {
                        matches!(frame.surface, Surface::Detail { item } if item.kind == ItemKind::Series && item.media == series.media)
                    });
                    match action {
                        SeriesNavigation::Open => {
                            if existing == Some(self.frames.len() - 1) {
                                select_series(
                                    self.frames.last_mut().unwrap(),
                                    selection,
                                );
                            } else {
                                let mut frame =
                                    self.frame(self.top().destination, surface);
                                select_series(&mut frame, selection);
                                self.frames.push(frame);
                            }
                        }
                        SeriesNavigation::Parent => {
                            if let Some(index) = existing {
                                self.frames.truncate(index + 1);
                            } else {
                                let frame =
                                    self.frame(self.top().destination, surface);
                                if self.frames.len() > 1
                                    && matches!(self.top().surface, Surface::Detail { item } if matches!(item.kind, ItemKind::Episode | ItemKind::Season))
                                {
                                    self.frames.pop();
                                }
                                self.frames.push(frame);
                            }
                            select_series(
                                self.frames.last_mut().unwrap(),
                                selection,
                            );
                        }
                        SeriesNavigation::Sibling => {
                            if let Some(episode) = selection.episode {
                                if let Some(index) = existing {
                                    self.frames.truncate(index + 1);
                                } else {
                                    let frame = self
                                        .frame(self.top().destination, surface);
                                    if self.frames.len() > 1
                                        && matches!(self.top().surface, Surface::Detail { item } if matches!(item.kind, ItemKind::Episode | ItemKind::Season))
                                    {
                                        self.frames.pop();
                                    }
                                    self.frames.push(frame);
                                }
                                select_series(
                                    self.frames.last_mut().unwrap(),
                                    selection,
                                );
                                let episode = ItemKey {
                                    kind: ItemKind::Episode,
                                    media: episode,
                                    series: Some(series.media),
                                    library: series.library,
                                };
                                let frame = self.frame(
                                    self.top().destination,
                                    Surface::Detail { item: episode },
                                );
                                self.frames.push(frame);
                            }
                        }
                    }
                    while self.frames.len() > MAX_FRAMES {
                        self.frames.remove(1);
                    }
                    self.restore_top(&mut effects);
                }
            }
            NavEvent::Observe {
                caller,
                anchor,
                focus,
            } => {
                if self.current(&caller) {
                    self.leave_top(anchor, focus);
                }
            }
            NavEvent::Expire { frame } => {
                self.retain_frames(|_, f| f.id != frame, &mut effects)
            }
            NavEvent::PlayStarted {
                caller,
                anchor,
                focus,
            } => {
                // A Play from a frame that is no longer on top, or from an
                // older session, is late and opens nothing (I2); a layer
                // already open keeps its first caller.
                if self.playback.is_none() && self.current(&caller) {
                    self.abandon_candidate();
                    let op = OpId(self.mint());
                    self.leave_top(anchor, focus);
                    self.playback = Some(Layer { op, caller });
                }
            }
            NavEvent::PlaybackEnded { op } => {
                if self.playback.is_some_and(|layer| {
                    layer.op == op && self.current(&layer.caller)
                }) {
                    self.playback = None;
                    self.restore_top(&mut effects);
                }
            }
            NavEvent::Back {
                source,
                context,
                anchor,
                focus,
            } => {
                if self.playback.is_none() {
                    self.leave_top(anchor, focus);
                }
                self.back(source, context, &mut effects)
            }
            NavEvent::Home { anchor, focus } => {
                self.abandon_candidate();
                if self.playback.is_none() {
                    self.leave_top(anchor, focus);
                }
                self.stop_playback(&mut effects);
                if self.top().destination != NavDestination::Home
                    || self.frames.len() > 1
                {
                    self.reset(NavDestination::Home);
                }
                self.restore_top(&mut effects);
            }
            NavEvent::Effect { op, result } => {
                self.effect(op, result, &mut effects)
            }
        }
        match self.persist_bytes() {
            Some(bytes) if bytes != self.persisted => {
                self.persisted = bytes.clone();
                effects.push(NavEffect::Persist {
                    slot: PERSIST_SLOT.to_owned(),
                    bytes,
                });
            }
            None if signed_in
                && self.authority.is_none()
                && !self.persisted.is_empty() =>
            {
                // Signing out clears what was stored for the old account.
                self.persisted.clear();
                effects.push(NavEffect::Persist {
                    slot: PERSIST_SLOT.to_owned(),
                    bytes: Vec::new(),
                });
            }
            _ => {}
        }
        let view = self.snapshot();
        let changed = (self.view.as_ref() != Some(&view)).then(|| {
            self.revision += 1;
            self.view = Some(view.clone());
            view
        });
        Step {
            revision: self.revision,
            view: changed,
            effects,
            wake_at_us: None,
        }
    }
}

// ------------------------------------------------------------ the envelope

const MAGIC: &[u8; 4] = b"FXNV";
const VERSION: u8 = 1;

fn destination_byte(destination: NavDestination) -> u8 {
    NavDestination::ALL
        .iter()
        .position(|d| *d == destination)
        .expect("every destination is listed") as u8
}

fn destination_from(byte: u8) -> Option<NavDestination> {
    NavDestination::ALL.get(usize::from(byte)).copied()
}

fn kind_byte(kind: ItemKind) -> u8 {
    match kind {
        ItemKind::Movie => 0,
        ItemKind::Series => 1,
        ItemKind::Season => 2,
        ItemKind::Episode => 3,
    }
}

fn kind_from(byte: u8) -> Option<ItemKind> {
    Some(match byte {
        0 => ItemKind::Movie,
        1 => ItemKind::Series,
        2 => ItemKind::Season,
        3 => ItemKind::Episode,
        _ => return None,
    })
}

struct Writer(Vec<u8>);

impl Writer {
    fn number(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn short(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn text(&mut self, value: &str) {
        self.short(value.len() as u32);
        self.0.extend_from_slice(value.as_bytes());
    }

    fn optional_text(&mut self, value: Option<&str>) {
        match value {
            Some(value) => {
                self.0.push(1);
                self.text(value);
            }
            None => self.0.push(0),
        }
    }

    fn uuid(&mut self, value: &Uuid) {
        self.0.extend_from_slice(value.as_bytes());
    }

    fn optional_uuid(&mut self, value: Option<&Uuid>) {
        match value {
            Some(value) => {
                self.0.push(1);
                self.uuid(value);
            }
            None => self.0.push(0),
        }
    }

    fn place(
        &mut self,
        anchor: &Option<ViewportAnchor>,
        focus: &Option<String>,
    ) {
        match anchor {
            Some(anchor) => {
                self.0.push(1);
                self.optional_text(anchor.item.as_deref());
                self.short(anchor.index);
                self.short(anchor.offset);
            }
            None => self.0.push(0),
        }
        self.optional_text(focus.as_deref());
    }
}

/// The stored form of the stack: the root and the newest frames above it,
/// with `high`, the highest frame or visit identity ever minted. Operation
/// identities are not stored, so a Play or a read changes nothing.
fn encode(
    authority: &Authority,
    high: u64,
    roots: &[RootMemory],
    frames: &[NavFrame],
) -> Vec<u8> {
    let mut w = Writer(Vec::new());
    w.0.extend_from_slice(MAGIC);
    w.0.push(VERSION);
    w.text(&authority.account.0);
    w.text(&authority.server.0);
    let skip = frames.len().saturating_sub(MAX_PERSISTED_FRAMES);
    let kept: Vec<&NavFrame> = frames
        .iter()
        .take(1)
        .chain(frames.iter().skip(1 + skip))
        .collect();
    w.number(high);
    w.0.push(roots.len() as u8);
    for root in roots {
        w.0.push(destination_byte(root.destination));
        w.place(&root.anchor, &root.focus);
    }
    w.0.push(kept.len() as u8);
    for frame in kept {
        w.number(frame.id.0);
        w.number(frame.visit.0);
        w.0.push(destination_byte(frame.destination));
        match frame.surface {
            Surface::Root => w.0.push(0),
            Surface::Detail { item } => {
                w.0.push(1);
                w.0.push(kind_byte(item.kind));
                w.uuid(&item.media.0);
                w.optional_uuid(item.series.as_ref().map(|s| &s.0));
                w.optional_uuid(item.library.as_ref().map(|l| &l.0));
            }
            Surface::CollectionMembers { collection } => {
                w.0.push(2);
                w.uuid(&collection.0);
            }
            Surface::Search => w.0.push(3),
            Surface::Settings => w.0.push(4),
            Surface::Editor => w.0.push(5),
        }
        w.place(&frame.anchor, &frame.focus);
    }
    w.0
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

    fn number(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn short(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn text(&mut self, max: usize) -> Option<String> {
        let len = self.short()? as usize;
        if len > max {
            return None;
        }
        String::from_utf8(self.take(len)?.to_vec()).ok()
    }

    fn key(&mut self) -> Option<Option<String>> {
        if !self.flag()? {
            return Some(None);
        }
        let key = self.text(MAX_KEY_BYTES)?;
        (!key.is_empty()).then_some(Some(key))
    }

    fn uuid(&mut self) -> Option<Uuid> {
        Some(Uuid::from_bytes(self.take(16)?.try_into().ok()?))
    }

    fn optional_uuid(&mut self) -> Option<Option<Uuid>> {
        if self.flag()? {
            Some(Some(self.uuid()?))
        } else {
            Some(None)
        }
    }

    fn place(&mut self) -> Option<(Option<ViewportAnchor>, Option<String>)> {
        let anchor = if self.flag()? {
            Some(ViewportAnchor {
                item: self.key()?,
                index: self.short()?,
                offset: self.short()?,
            })
        } else {
            None
        };
        Some((anchor, self.key()?))
    }
}

/// The identities of the frames stored `bytes` hold, root first; empty for
/// bytes that are malformed or break a bound (I5). Hosts keep what they store
/// per frame (a frame's route, a TV rail) for these frames only.
pub fn stored_frames(bytes: &[u8]) -> Vec<FrameId> {
    decode_any(bytes)
        .map(|(_, _, stored)| {
            stored.frames.iter().map(|frame| frame.id).collect()
        })
        .unwrap_or_default()
}

/// Stored bytes back to a stack for `authority`, or `None` for anything
/// malformed, another account or server, or a stack that breaks a bound (I5).
fn decode(bytes: &[u8], authority: &Authority) -> Option<Stored> {
    decode_any(bytes)
        .filter(|(account, server, _)| {
            *account == authority.account.0 && *server == authority.server.0
        })
        .map(|(_, _, stored)| stored)
}

/// Stored bytes back to their account, server and stack.
fn decode_any(bytes: &[u8]) -> Option<(String, String, Stored)> {
    let mut r = Reader { data: bytes };
    if r.take(4)? != MAGIC || r.byte()? != VERSION {
        return None;
    }
    let account = r.text(MAX_KEY_BYTES)?;
    let server = r.text(MAX_KEY_BYTES)?;
    let high = r.number()?;
    let mut roots: Vec<RootMemory> = Vec::new();
    for _ in 0..r.byte()? {
        let destination = destination_from(r.byte()?)?;
        let (anchor, focus) = r.place()?;
        if roots.iter().any(|root| root.destination == destination) {
            return None;
        }
        roots.push(RootMemory {
            destination,
            anchor,
            focus,
        });
    }
    let count = usize::from(r.byte()?);
    if count == 0 || count > MAX_PERSISTED_FRAMES {
        return None;
    }
    let mut frames: Vec<NavFrame> = Vec::new();
    for _ in 0..count {
        let id = FrameId(r.number()?);
        let visit = VisitId(r.number()?);
        let destination = destination_from(r.byte()?)?;
        let surface = match r.byte()? {
            0 => Surface::Root,
            1 => Surface::Detail {
                item: ItemKey {
                    kind: kind_from(r.byte()?)?,
                    media: MediaKey(r.uuid()?),
                    series: r.optional_uuid()?.map(MediaKey),
                    library: r.optional_uuid()?.map(LibraryKey),
                },
            },
            2 => Surface::CollectionMembers {
                collection: CollectionKey(r.uuid()?),
            },
            3 => Surface::Search,
            4 => Surface::Settings,
            5 => Surface::Editor,
            _ => return None,
        };
        let (anchor, focus) = r.place()?;
        // Only the first frame is a root; identities are unique and were
        // minted before the stored counter.
        let root = surface == Surface::Root;
        if root != frames.is_empty()
            || id.0 == 0
            || id.0 > high
            || visit.0 == 0
            || visit.0 > high
            || frames.iter().any(|f| f.id == id || f.visit == visit)
        {
            return None;
        }
        frames.push(NavFrame {
            id,
            visit,
            destination,
            surface,
            anchor,
            focus,
        });
    }
    if !r.data.is_empty() {
        return None;
    }
    Some((
        account,
        server,
        Stored {
            high,
            roots,
            frames,
        },
    ))
}
