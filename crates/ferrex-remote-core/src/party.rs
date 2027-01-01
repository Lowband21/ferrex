//! An opt-in extension of remote intents. Each screen keeps its own ordinary
//! playback session. A room outlives any one server-clock timeline.
//! Nothing here grants another account access to a device or its queue.
use crate::wire::{Action, PlaybackTimeline, Text};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const PARTY_VERSION: u16 = 2;
/// Version 4 adds direct channel admission. Invitations still use v2.
pub const CHANNEL_VERSION: u16 = 4;
/// Version 5 adds guarded idle starts and authenticated solo presence.
pub const PRESENCE_VERSION: u16 = 5;
/// Version 6 can start a private channel in a fully seated device group.
/// Older screens can still join an existing programme through v4 Joined.
pub const PRIVATE_CHANNEL_VERSION: u16 = 6;
/// Version 7 routes Music through a verified catalog selection on every device.
pub const LISTENING_VERSION: u16 = 7;
/// Version 8 takes a seat back after the server restarted.
pub const RETURN_VERSION: u16 = 8;

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn party_protocol() -> u16 {
    RETURN_VERSION
}
pub const PARTY_QUEUE_LIMIT: usize = 32;
pub const PARTY_PAGE_SIZE: usize = 12;
pub const MAX_SCREENS: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PartyRequest {
    /// Move this screen's acknowledged Music order onto a group clock.
    /// Invites and cross-account joins are unavailable on this route.
    PlayQueue {
        station: Uuid,
        position_us: u64,
        playing: bool,
    },
    WatchChannel {
        channel: Uuid,
        alone: bool,
    },
    /// An attached player without a public clock, including a solo start.
    /// Never joins, publishes, changes playback or records watch history.
    ChannelPulse {
        channel: Uuid,
        launch: Uuid,
    },
    ChannelPlayback {
        output: Option<ChannelOutput>,
    },
    /// Recover an already playing native host after a socket interruption.
    /// This can never start playback, join as a guest or displace a host.
    ResumeChannel {
        output: ChannelOutput,
    },
    /// Explicit transport command, separate from opening a playlist or
    /// browsing the active order. The confirmation is scoped to one play.
    PlaylistPick {
        room: Uuid,
        occurrence: Uuid,
        revision: u64,
        entry: Uuid,
    },
    ChannelStep {
        room: Uuid,
        occurrence: Uuid,
        revision: u64,
        previous: bool,
    },
    Discover,
    Route {
        route: crate::devices::DeviceRoute,
    },
    AcceptDevice {
        ticket: Uuid,
        host: Option<crate::devices::DeviceStart>,
    },
    DeclineDevice {
        ticket: Uuid,
    },
    /// Create an empty room while browsing.
    Open {
        shared: bool,
    },
    Find {
        room: Uuid,
        catalog: PartyCatalog,
        offset: u32,
    },
    /// The server resolves the title and each participant's permission.
    Choose {
        room: Uuid,
        revision: u64,
        choice: PartyChoice,
        play: bool,
    },
    Edit {
        room: Uuid,
        queue_revision: u64,
        entry: Uuid,
        change: PartyEdit,
    },
    Stop {
        room: Uuid,
        revision: u64,
    },
    /// Leaving the player is local. A change of scene always starts every screen.
    Watching {
        room: Uuid,
        occurrence: Uuid,
        watching: bool,
    },
    Finished {
        room: Uuid,
        occurrence: Uuid,
        revision: u64,
    },
    Create {
        target: PartyTarget,
        position_us: u64,
        shared: bool,
    },
    Join {
        code: Text,
    },
    JoinOwn {
        room: Uuid,
    },
    Resume {
        room: Uuid,
    },
    /// Take a seat back from a server that restarted meanwhile. The clock of
    /// the room began anew, and the first screen that still plays says where
    /// the party is.
    Return {
        room: Uuid,
        start: Option<crate::devices::DeviceStart>,
    },
    Cancel {
        admission: Uuid,
    },
    Control {
        room: Uuid,
        revision: u64,
        action: Action,
    },
    Share {
        room: Uuid,
        revision: u64,
        shared: bool,
    },
    Transfer {
        room: Uuid,
        revision: u64,
        member: Uuid,
    },
    Report {
        room: Uuid,
        revision: u64,
        health: PartyHealth,
    },
    Leave {
        room: Uuid,
    },
    End {
        room: Uuid,
    },
    /// Suspend the remainder of a personal turn without marking it watched.
    NextTurn {
        room: Uuid,
        occurrence: Uuid,
        revision: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PartyHealth {
    Loading,
    Aligning,
    Ready,
    BestEffort,
    Buffering,
    Reconnecting,
    Browsing,
}

/// Pin both the logical kind and the edition actually open on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PartyTarget {
    pub item: Uuid,
    pub file: Uuid,
    pub episode: bool,
}

/// A sample from the actual channel renderer. A new launch is distinct
/// even if a programme plays the same file twice in a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ChannelOutput {
    pub channel: Uuid,
    pub launch: Uuid,
    pub target: PartyTarget,
    pub position_us: u64,
    pub playing: bool,
}

/// Present only for direct channel participants. The existing shared flag
/// determines who can control playback. A copied party lineup has no link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ChannelLink {
    pub channel: Uuid,
    pub previous: bool,
    pub next: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "uniffi", uniffi(default = false))]
    pub next_turn: bool,
    /// A direct Music group. These identifiers describe the same occurrence
    /// to each renderer without distributing anyone else's stream authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature="uniffi",uniffi(default=None))]
    pub playlist: Option<PlaylistLink>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PlaylistLink {
    pub library: Uuid,
    pub entry: Uuid,
    pub rendition: Uuid,
    pub individual: bool,
    pub record_listens: bool,
    #[serde(default)]
    #[cfg_attr(feature = "uniffi", uniffi(default = false))]
    pub personal_queue: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum LiveNavigation {
    Previous,
    Next,
    NextTurn,
}

impl ChannelLink {
    /// Clients and the hub bind the same offered action to one exact play.
    pub(crate) fn command(
        &self,
        room: Uuid,
        occurrence: Uuid,
        revision: u64,
        step: LiveNavigation,
    ) -> Option<PartyRequest> {
        use LiveNavigation::*;
        let available = match step {
            Previous => self.previous,
            Next => self.next,
            NextTurn => self.playlist.is_none() && self.next_turn,
        };
        available.then_some(match step {
            Previous | Next => PartyRequest::ChannelStep {
                room,
                occurrence,
                revision,
                previous: step == Previous,
            },
            NextTurn => PartyRequest::NextTurn {
                room,
                occurrence,
                revision,
            },
        })
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn live_channel_command(
    room: &PartySnapshot,
    step: LiveNavigation,
) -> Option<PartyRequest> {
    let live = room.live()?;
    if !room.shared && !(live.playlist.is_some() && room.host()) {
        return None;
    }
    live.command(room.room, room.occurrence()?, room.revision, step)
}

/// Only the authenticated content resolver supplies these fields. The file
/// identifies the exact cut. Each player still needs its own stream ticket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PartyMedia {
    pub item: Uuid,
    pub file: Uuid,
    pub episode: bool,
    pub title: Text,
    pub duration_us: Option<u64>,
}

impl PartyMedia {
    pub fn target(&self) -> PartyTarget {
        PartyTarget {
            item: self.item,
            file: self.file,
            episode: self.episode,
        }
    }
}

/// The catalog and these choices are private to the selecting link. The
/// shared queue carries opaque entry IDs, never someone else's channel IDs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PartyCatalog {
    /// An admitted listener may page through the active order. MAX offset
    /// opens the page containing the current occurrence.
    Playlist {
        channel: Uuid,
        occurrence: Uuid,
    },
    Titles {
        query: Text,
    },
    Episodes {
        series: Uuid,
    },
    Channels,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PartyChoice {
    Item { target: PartyTarget },
    Series { series: Uuid },
    Channel { channel: Uuid, revision: u64 },
    Queued { entry: Uuid },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PartyResult {
    pub choice: PartyChoice,
    pub title: Text,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PartyPage {
    pub catalog: PartyCatalog,
    pub offset: u32,
    pub more: bool,
    pub results: Vec<PartyResult>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PartyEdit {
    Earlier,
    Later,
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PartyEntry {
    pub id: Uuid,
    /// A late joiner with more limited library access sees a placeholder.
    pub title: Option<Text>,
    pub channel: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PartyProgramme {
    /// Unique even when the next choice is the same file.
    pub occurrence: Option<Uuid>,
    pub channel: Option<Text>,
    pub queue_revision: u64,
    pub queue: Vec<PartyEntry>,
    pub blocked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "uniffi", uniffi(default = None))]
    pub live: Option<ChannelLink>,
}

/// Room-local identity, never an account or device UUID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PartyMember {
    pub id: Uuid,
    pub name: Text,
    pub platform: Text,
    pub health: PartyHealth,
    pub host: bool,
    /// Only the current host needs to know where hosting can move.
    pub can_host: bool,
    pub yours: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PartySnapshot {
    pub room: Uuid,
    pub media: Option<PartyMedia>,
    /// A v1 room has exactly one file and no programme.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub programme: Option<PartyProgramme>,
    /// Present only on the host's link.
    pub code: Option<Text>,
    pub members: Vec<PartyMember>,
    pub shared: bool,
    pub waiting: bool,
    pub timeline: PlaybackTimeline,
    /// Increments for transport or authority changes, independently of
    /// presence updates. Concurrent seeks cannot resurrect an old timeline.
    pub revision: u64,
    pub sequence: u64,
}

impl PartySnapshot {
    pub fn live(&self) -> Option<ChannelLink> {
        self.programme.as_ref().and_then(|p| p.live)
    }
    pub fn host(&self) -> bool {
        self.code.is_some()
            || (self.live().is_some()
                && self.members.iter().any(|s| s.yours && s.host))
    }
    pub fn can_control(&self) -> bool {
        self.media.is_some() && (self.host() || (self.shared && !self.waiting))
    }
    pub fn can_stop(&self) -> bool {
        self.programme.is_some()
            && self.media.is_some()
            && (self.code.is_some()
                || (self.live().is_some() && self.shared)
                || (self.host()
                    && self.live().is_some_and(|c| c.playlist.is_some())))
    }
    pub fn occurrence(&self) -> Option<Uuid> {
        self.programme.as_ref().and_then(|p| p.occurrence)
    }
    pub fn target(&self) -> Option<PartyTarget> {
        self.media.as_ref().map(PartyMedia::target)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PartyListing {
    pub room: Uuid,
    pub device: Text,
    pub screens: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PartyProblem {
    Unavailable,
    Busy,
    Full,
    TooManyAttempts,
    HostOnly,
    Changed,
    Ended,
    Disconnected,
    QueueFull,
    CannotShare,
    NoProgramme,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PartyEvent {
    /// Execute the original account-scoped play only after this reply.
    ChannelReady {
        request: Uuid,
        channel: Uuid,
        publish: bool,
        /// Only an advisory hint. The issuer locks and rechecks the mode.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        idle: bool,
    },
    ChannelDetached {
        channel: Uuid,
    },
    ChannelAudience {
        channel: Uuid,
        viewers: u32,
    },
    PrepareDevice {
        prompt: crate::devices::DevicePrompt,
    },
    Routed {
        request: Uuid,
    },
    /// Only the named seat can release its bound output. The last screen
    /// of an automatic group keeps playing as an ordinary solo session.
    ReleaseDevice {
        room: Uuid,
        member: Uuid,
        stop: bool,
    },
    /// This screen can now open a delivery for the requested occurrence.
    Watching {
        request: Uuid,
    },
    Results {
        request: Uuid,
        page: PartyPage,
    },
    Selected {
        request: Uuid,
    },
    Rooms {
        request: Uuid,
        rooms: Vec<PartyListing>,
    },
    Joined {
        request: Uuid,
        snapshot: PartySnapshot,
    },
    Changed {
        snapshot: PartySnapshot,
    },
    Left {
        room: Uuid,
        reason: Option<PartyProblem>,
    },
    Refused {
        request: Uuid,
        problem: PartyProblem,
    },
}

pub fn normalized_code(input: &str) -> Option<String> {
    let code: String = input
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (code.len() == 6
        && code
            .bytes()
            .all(|c| b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789".contains(&c)))
    .then_some(code)
}
