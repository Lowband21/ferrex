//! The record of what people changed on a server.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// Which changes to list. What is left out matches everything.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerChangesQuery {
    /// An account's id, or its user name. Only the name still finds what a
    /// deleted account did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    /// How the action begins: `library.` or `library.update`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_id: Option<String>,
    /// From this moment on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<DateTime<Utc>>,
    /// Before this moment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until: Option<DateTime<Utc>>,
    /// [`ServerChangesPage::next_cursor`] of the page before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// Changes, the newest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerChangesPage {
    pub changes: Vec<ServerChange>,
    /// Asks for older ones. `None` when there are none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerChange {
    pub id: Uuid,
    pub changed_at: DateTime<Utc>,
    /// `None` when the server itself acted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<ChangeActor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// Never changes its meaning, unlike [`Self::summary`].
    pub action: String,
    pub target: ChangeTarget,
    /// A sentence without its subject: `Deleted the account anna`.
    pub summary: String,
    /// An edit has only what differs, a removal everything there was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Value>,
    /// Details are left out, because they name a library that the reader may
    /// not see.
    #[serde(default)]
    pub withheld: bool,
}

/// Who made a change, by the user name they had.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeActor {
    /// `None` when the account is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Uuid>,
    pub name: String,
}

/// What was changed, by the name it had.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeTarget {
    /// Such as `library`, `user`, `settings`, `backup`, `task` or `server`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}
