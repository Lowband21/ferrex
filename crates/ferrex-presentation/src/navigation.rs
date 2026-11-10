//! Navigation: logical history frames, caller tokens, the return target and
//! the Back policy (user plan, Phase 1; D14, D15, S10).
//!
//! Rust keeps the logical half of navigation: which destination is shown,
//! which frames are stacked above its root, and where each frame's viewport
//! was (an item key plus host hints, per visit). Hosts keep the visual half
//! (I6): they map a [`NavEffect::Restore`] onto Iced scroll ids,
//! `LazyListState`, `FocusRequester` or TV focus, and report a frame's anchor
//! when they leave it.
//!
//! A playback layer opens over the frame where Play was pressed (D15) and is
//! identified by an operation the controller mints; a late or repeated end
//! for an older layer is dropped inside `step` (I2).

use crate::collection_save::CollectionKey;
use crate::core::{Authority, Controller, Now, OpId, Step};
use crate::play_intent::MediaKey;
use serde::{Deserialize, Serialize};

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

/// A top-level destination.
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
}

/// What a frame shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum Surface {
    /// The destination's root surface: Home, a library grid, the
    /// collections directory.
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

/// Where a frame's viewport was (I6): a logical item plus host hints.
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
    /// What it shows.
    pub surface: Surface,
    /// Its viewport when the user left it.
    pub anchor: Option<ViewportAnchor>,
    /// Its focused item when the user left it (ten-foot desktop, TV).
    pub focus: Option<String>,
}

/// Names the frame an action was taken on. A result carrying a token whose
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
    /// Stop playback and return to the frame where Play was pressed.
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
/// Back stays. At Home, system Back exits on Android and does nothing on
/// desktop. On a connection-recovery surface the phone exits and the other
/// form factors keep the surface.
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
    } else if source == BackSource::Explicit {
        BackAction::StayOnSurface
    } else if destination != NavDestination::Home {
        BackAction::ReturnHome
    } else if android {
        BackAction::ExitApp
    } else {
        BackAction::StayOnSurface
    }
}

/// Work for the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum NavEffect {
    /// Show `frame` and map its anchor and focus onto the host's own scroll
    /// and focus state. No anchor means a fresh visit: start at the top.
    Restore {
        /// The frame now on top.
        frame: FrameId,
        /// Where its viewport was.
        anchor: Option<ViewportAnchor>,
        /// Its focused item.
        focus: Option<String>,
    },
    /// Stop the playback layer `op`.
    StopPlayback {
        /// The layer.
        op: OpId,
    },
    /// Close diagnostics.
    CloseDiagnostics,
    /// Exit the app.
    ExitApp,
}

/// Events the navigation controller accepts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum NavEvent {
    /// The signed-in account, server or session, or none. Another account or
    /// server starts over at Home; a new epoch of the same one keeps the
    /// frames and drops the playback layer, so its late end is dropped.
    Bind {
        /// The authority, or none when signed out.
        authority: Option<Authority>,
    },
    /// A top-level destination was chosen. Frames above the new root are
    /// dropped, so a later Back cannot land on another destination's frame.
    SelectDestination {
        /// The destination.
        destination: NavDestination,
    },
    /// A surface opened above the current frame.
    Open {
        /// What opened.
        surface: Surface,
        /// The current frame's viewport as the user left it.
        anchor: Option<ViewportAnchor>,
        /// The current frame's focused item.
        focus: Option<String>,
    },
    /// Playback was admitted from the frame named by `caller` (D15).
    PlayStarted {
        /// The frame where Play was pressed.
        caller: CallerToken,
        /// That frame's viewport.
        anchor: Option<ViewportAnchor>,
        /// That frame's focused item.
        focus: Option<String>,
    },
    /// The playback layer `op` ended (Stop, end of file, an exit). Dropped
    /// unless `op` is the open layer (I2): an end is consumed once.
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
    },
    /// The user pressed Home.
    Home,
}

/// The live stack bound.
pub const MAX_FRAMES: usize = 64;

/// What the host renders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct NavView {
    /// The destination shown.
    pub destination: NavDestination,
    /// The frame on top.
    pub top: NavFrame,
    /// Frames from the root to the top, inclusive.
    pub depth: u32,
    /// The token for actions taken on the top frame.
    pub caller: CallerToken,
    /// The open playback layer.
    pub playback: Option<OpId>,
    /// What system Back would do, without diagnostics or recovery.
    pub system_back: BackAction,
    /// What an on-screen Back would do.
    pub explicit_back: BackAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layer {
    op: OpId,
    caller: CallerToken,
}

/// The navigation controller.
#[derive(Debug)]
pub struct Navigation {
    form: FormFactor,
    authority: Option<Authority>,
    destination: NavDestination,
    frames: Vec<NavFrame>,
    playback: Option<Layer>,
    next_id: u64,
    revision: u64,
    view: Option<NavView>,
}

impl Navigation {
    /// A controller at Home for `form`.
    pub fn new(form: FormFactor) -> Self {
        let mut nav = Self {
            form,
            authority: None,
            destination: NavDestination::Home,
            frames: Vec::new(),
            playback: None,
            next_id: 0,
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

    fn frame(&mut self, surface: Surface) -> NavFrame {
        NavFrame {
            id: FrameId(self.mint()),
            visit: VisitId(self.mint()),
            surface,
            anchor: None,
            focus: None,
        }
    }

    fn reset(&mut self, destination: NavDestination) {
        self.destination = destination;
        let root = self.frame(Surface::Root);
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
        let top = self.top();
        caller.frame == top.id
            && caller.visit == top.visit
            && caller.epoch == self.epoch()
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
                self.destination,
            )
        };
        NavView {
            destination: self.destination,
            caller: CallerToken {
                frame: top.id,
                visit: top.visit,
                epoch: self.epoch(),
            },
            top,
            depth: depth as u32,
            playback: self.playback.map(|layer| layer.op),
            system_back: back(BackSource::System),
            explicit_back: back(BackSource::Explicit),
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
            self.destination,
        ) {
            BackAction::CloseDiagnostics => {
                effects.push(NavEffect::CloseDiagnostics)
            }
            BackAction::ClosePlayback => {
                self.stop_playback(effects);
                self.restore_top(effects);
            }
            BackAction::PopFrame => {
                self.frames.pop();
                self.restore_top(effects);
            }
            BackAction::ReturnHome => {
                self.reset(NavDestination::Home);
                self.restore_top(effects);
            }
            BackAction::ExitApp => effects.push(NavEffect::ExitApp),
            BackAction::StayOnSurface => {}
        }
    }
}

impl Controller for Navigation {
    type Event = NavEvent;
    type Effect = NavEffect;
    type View = NavView;

    fn step(&mut self, event: NavEvent, _now: Now) -> Step<NavView, NavEffect> {
        let mut effects = Vec::new();
        match event {
            NavEvent::Bind { authority } => {
                let same_identity = match (&self.authority, &authority) {
                    (Some(old), Some(new)) => {
                        old.account == new.account && old.server == new.server
                    }
                    (None, None) => true,
                    _ => false,
                };
                if self.authority != authority {
                    // An epoch change leaves no layer whose end could land.
                    self.playback = None;
                    if !same_identity {
                        self.reset(NavDestination::Home);
                        self.authority = authority;
                        self.restore_top(&mut effects);
                    } else {
                        self.authority = authority;
                    }
                }
            }
            NavEvent::SelectDestination { destination } => {
                self.stop_playback(&mut effects);
                if destination != self.destination || self.frames.len() > 1 {
                    self.reset(destination);
                    self.restore_top(&mut effects);
                }
            }
            NavEvent::Open {
                surface,
                anchor,
                focus,
            } => {
                if self.playback.is_none() && self.top().surface != surface {
                    let top = self.frames.last_mut().expect("a root frame");
                    top.anchor = anchor;
                    top.focus = focus;
                    let frame = self.frame(surface);
                    self.frames.push(frame);
                    if self.frames.len() > MAX_FRAMES {
                        // Keep the root; drop the oldest frame above it.
                        self.frames.remove(1);
                    }
                    self.restore_top(&mut effects);
                }
            }
            NavEvent::PlayStarted {
                caller,
                anchor,
                focus,
            } => {
                // A Play from a frame that is no longer on top, or from an
                // older session, is late and opens nothing (I2).
                if self.playback.is_none() && self.current(&caller) {
                    let op = OpId(self.mint());
                    let top = self.frames.last_mut().expect("a root frame");
                    top.anchor = anchor;
                    top.focus = focus;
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
            NavEvent::Back { source, context } => {
                self.back(source, context, &mut effects)
            }
            NavEvent::Home => {
                self.stop_playback(&mut effects);
                if self.destination != NavDestination::Home
                    || self.frames.len() > 1
                {
                    self.reset(NavDestination::Home);
                }
                self.restore_top(&mut effects);
            }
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
