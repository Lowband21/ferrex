//! POST a library page request, optionally with one revisioned decision.
pub use ferrex_api_types::api::types::catalog::music_review::*;

pub const PATH: &str = "/api/v1/admin/review/music";

/// Explicit administrator check against one fixed catalog release.
pub const REFERENCE: &str = "/api/v1/admin/review/music/reference";
