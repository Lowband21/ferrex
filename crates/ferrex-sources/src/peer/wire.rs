//! What two servers tell each other. Each of them can be older than the other,
//! so everything new here has to be optional.

use crate::offer::Section;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Uses an invitation.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Join {
    /// The secret of the invitation.
    pub invitation: String,
    /// What the server that asks calls itself. Only its key proves anything.
    pub name: String,
    /// A hash of its half of the digits that both owners compare. So it is
    /// bound to that half before it knows the other one, and nobody in between
    /// can try keys until both owners see the same digits.
    pub seal: String,
}

/// An invitation is as good as a key until somebody uses it.
impl fmt::Debug for Join {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Join")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// What came of that.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Joined {
    /// Whether somebody still has to agree.
    pub state: State,
    /// What the other server calls itself.
    pub name: String,
    /// Its half of the digits. Answer with [`Confirm`]. Absent if the share is
    /// active already.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub half: Option<String>,
}

/// The half that a [`Join`] was sealed with. Now both sides know the digits.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Confirm {
    /// What [`Join::seal`] is the hash of.
    pub half: String,
}

/// Nobody else has to see it before the digits are there.
impl fmt::Debug for Confirm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Confirm").finish_non_exhaustive()
    }
}

/// How far a share is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Its owner has not agreed yet.
    Asked,
    /// It can be used.
    Active,
    /// It is over.
    Ended,
    /// From a newer server.
    #[serde(other)]
    Unknown,
}

/// What a server lets another one use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Share {
    /// Whether it can be used.
    pub state: State,
    /// What the server that shares calls itself.
    pub name: String,
    /// Streams at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub streams: Option<u32>,
    /// Different people who may watch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewers: Option<u32>,
    /// When it ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends: Option<DateTime<Utc>>,
    /// Its libraries and collections.
    #[serde(default)]
    pub sections: Vec<Section>,
}

/// Some of what is shared.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Page {
    /// Each is an [`Offer`](crate::offer::Offer). They are read one by one, so
    /// that one of a new kind costs nobody the others.
    pub titles: Vec<serde_json::Value>,
    /// Ask for more with this. Absent on the last page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}
