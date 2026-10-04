//! Server-derived authority for catalog reads. A client filter can only narrow it.
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::types::LibraryId;

/// An in-process capability resolved from the authenticated account and database.
/// It is deliberately not Deserialize: request bodies cannot manufacture access.
#[derive(Debug, Clone)]
pub struct AuthorizedCorpus {
    account_id: Uuid,
    server_id: Uuid,
    policy_revision: i64,
    corpus_revision: i64,
    library_ids: Vec<LibraryId>,
}

impl AuthorizedCorpus {
    pub(crate) fn from_policy(
        account_id: Uuid,
        server_id: Uuid,
        policy_revision: i64,
        corpus_revision: i64,
        mut library_ids: Vec<LibraryId>,
    ) -> Self {
        library_ids.sort();
        library_ids.dedup();
        Self {
            account_id,
            server_id,
            policy_revision,
            corpus_revision,
            library_ids,
        }
    }

    pub fn account_id(&self) -> Uuid {
        self.account_id
    }
    pub fn server_id(&self) -> Uuid {
        self.server_id
    }
    pub fn policy_revision(&self) -> i64 {
        self.policy_revision
    }
    pub fn corpus_revision(&self) -> i64 {
        self.corpus_revision
    }
    pub fn library_ids(&self) -> &[LibraryId] {
        &self.library_ids
    }
    pub fn permits_library(&self, library_id: LibraryId) -> bool {
        self.library_ids.binary_search(&library_id).is_ok()
    }

    /// Empty requested scope means all *authorized* libraries; an empty result
    /// always means no access, never an instruction to remove the SQL predicate.
    pub fn intersect_libraries(
        &self,
        requested: &[LibraryId],
    ) -> Vec<LibraryId> {
        if requested.is_empty() {
            return self.library_ids.clone();
        }
        self.library_ids
            .iter()
            .copied()
            .filter(|id| requested.contains(id))
            .collect()
    }

    pub fn verification_snapshot(
        &self,
        now: DateTime<Utc>,
    ) -> ContentAccessSnapshot {
        ContentAccessSnapshot {
            account_id: self.account_id,
            server_id: self.server_id,
            policy_revision: self.policy_revision,
            corpus_revision: self.corpus_revision,
            permitted_library_ids: self.library_ids.clone(),
            verified_at: now,
            expires_at: now + Duration::hours(24),
        }
    }

    /// Snapshots describe cache provenance; they never grant server access.
    /// Compare to freshly resolved authority whenever online, including known
    /// revocations. Cached clients must also fail closed at the 24-hour boundary.
    pub fn verifies_snapshot(
        &self,
        snapshot: &ContentAccessSnapshot,
        now: DateTime<Utc>,
    ) -> bool {
        snapshot.account_id == self.account_id
            && snapshot.server_id == self.server_id
            && snapshot.policy_revision == self.policy_revision
            && snapshot.corpus_revision == self.corpus_revision
            && snapshot.permitted_library_ids == self.library_ids
            && snapshot.verified_at <= now
            && snapshot.expires_at > now
            && snapshot.expires_at > snapshot.verified_at
            && snapshot.expires_at <= snapshot.verified_at + Duration::hours(24)
    }
}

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
