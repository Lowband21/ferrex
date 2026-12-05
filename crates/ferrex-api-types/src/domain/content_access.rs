//! Content-access facts the server shares with clients: the account policy
//! and the cache-provenance snapshot. The capability that grants catalog reads,
//! `AuthorizedCorpus`, stays in ferrex-core.
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::types::LibraryId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentAccessSnapshot {
    pub account_id: Uuid,
    pub server_id: Uuid,
    pub policy_revision: i64,
    pub corpus_revision: i64,
    pub permitted_library_ids: Vec<LibraryId>,
    pub verified_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountContentPolicy {
    pub account_id: Uuid,
    pub all_libraries: bool,
    pub library_ids: Vec<LibraryId>,
    pub revision: i64,
    pub updated_at: DateTime<Utc>,
    pub updated_by: Option<Uuid>,
}

impl ContentAccessSnapshot {
    /// Clock check shared by cache consumers. Account/server and known revisions
    /// must also match the active authenticated identity before using bytes.
    pub fn is_current_at(&self, now: DateTime<Utc>) -> bool {
        self.verified_at <= now
            && self.expires_at > now
            && self.expires_at > self.verified_at
            && self.expires_at <= self.verified_at + Duration::hours(24)
            && self.policy_revision > 0
            && self.corpus_revision > 0
    }
}
