//! Bounded, read-only hydration of server-authorized typed identities.
use ferrex_model::{LibraryId, Media, MediaID};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MEDIA_REFERENCES_VERSION: u16 = 1;
pub const MEDIA_REFERENCES_LIMIT: usize = 50;
/// Finite encoded JSON envelope ceiling shared with native hydration adapters.
pub const MEDIA_REFERENCES_MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MediaReferenceAuthority {
    pub account_id: Uuid,
    pub server_id: Uuid,
    pub policy_revision: i64,
    pub corpus_revision: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolveMediaReferencesRequest {
    pub schema_version: u16,
    pub request_id: Uuid,
    pub media_ids: Vec<MediaID>,
    pub expected: Option<MediaReferenceAuthority>,
}
/// Exactly one entry per requested typed identity, in request order.
/// Both optional fields are absent for denied, missing or unavailable media.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedMediaReference {
    pub media_id: MediaID,
    pub library_id: Option<LibraryId>,
    pub reference: Option<Media>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolveMediaReferencesResponse {
    pub schema_version: u16,
    pub request_id: Uuid,
    pub authority: MediaReferenceAuthority,
    pub items: Vec<ResolvedMediaReference>,
}
