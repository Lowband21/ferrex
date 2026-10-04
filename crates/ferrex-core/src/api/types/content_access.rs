//! Administrative policy inputs and account cache-verification outputs.
pub use crate::domain::content_access::{
    AccountContentPolicy, ContentAccessSnapshot,
};
use crate::types::LibraryId;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateContentAccessRequest {
    /// Optimistic concurrency prevents one administrator from overwriting another.
    pub expected_revision: i64,
    pub all_libraries: bool,
    #[serde(default)]
    pub library_ids: Vec<LibraryId>,
}
