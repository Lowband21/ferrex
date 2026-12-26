//! An explicit, unanimous replay while the ordinary party stays paused.
//! This protocol neither seeks nor advances the party's timeline.
use super::StoryReel;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Selection {
    Callback,
    Recap,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Together {
    Join {
        room: Uuid,
        revision: u64,
        file_id: Uuid,
        source_revision: String,
        position_ms: u64,
        selection: Selection,
    },
    Poll {
        id: Uuid,
    },
    Ready {
        id: Uuid,
    },
    Leave {
        id: Uuid,
    },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Waiting,
    Preparing,
    Loading,
    Playing,
    NoMatch,
    Ended,
}

/// Everyone sees only the same result and timeline. Never list who has
/// watched something, who opted in or where another person's gaps are.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Shared {
    pub id: Uuid,
    pub clock_id: Uuid,
    pub phase: Phase,
    pub reel: Option<StoryReel>,
    pub start_us: Option<u64>,
}
