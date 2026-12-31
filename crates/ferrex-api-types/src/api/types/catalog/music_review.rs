//! An album comparison uses catalog identities and release IDs. Clients
//! never supply metadata to publish or addresses to retrieve.
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub library: Uuid,
    pub after: Option<Uuid>,
    /// Literal album title or artist substring in the library's saved comparisons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    pub decided: bool,
    pub decision: Option<Decision>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    pub album: Uuid,
    pub revision: i64,
    pub action: Action,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Choose(Uuid),
    Skip,
    Undo,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page {
    pub items: Vec<Album>,
    pub next: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Album {
    pub album: Uuid,
    pub revision: i64,
    pub title: String,
    pub artist: String,
    pub edition: String,
    pub tracks: Vec<Track>,
    pub reason: String,
    pub candidates: Vec<Candidate>,
    pub chosen: Option<Uuid>,
    pub skipped: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub id: Uuid,
    pub title: String,
    pub artist: String,
    pub edition: String,
    pub differences: Vec<String>,
    pub tracks: Vec<Track>,
    pub selectable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    /// Zero indicates an unknown local position.
    pub disc: u32,
    pub position: u32,
    pub title: String,
    pub artist: String,
    pub duration_ms: Option<u64>,
}
