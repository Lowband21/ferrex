//! An opt-in extension of remote intents. Each screen keeps its own ordinary
//! playback session. A room shares only one title and its server-clock timeline.
//! Nothing here grants another account access to a device or its queue.
use crate::wire::{Action, PlaybackTimeline, Text};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const PARTY_VERSION: u16 = 1;
pub const MAX_SCREENS: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PartyRequest {
    Discover,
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
}

/// Pin both the logical kind and the edition actually open on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PartyTarget {
    pub item: Uuid,
    pub file: Uuid,
    pub episode: bool,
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
    pub media: PartyMedia,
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
    pub fn host(&self) -> bool {
        self.code.is_some()
    }
    pub fn can_control(&self) -> bool {
        self.host() || (self.shared && !self.waiting)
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PartyEvent {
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
