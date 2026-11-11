//! Bounded metadata hydration for already disclosed typed identities. This
//! transport never changes collection membership or infers authorization.
use ferrex_core::domain::content_access::ContentAccessSnapshot;
use ferrex_core::player_prelude::MediaOps;
use ferrex_model::{LibraryId, Media, MediaID};
use ferrex_player_foundation::repository::{RepositoryError, RepositoryResult};
use std::collections::HashSet;
use uuid::Uuid;

pub const MAX_REFERENCE_HYDRATION: usize = 50;
/// Match the server's finite ceiling for 50 complete references, including
/// cast, crew, localized metadata and artwork identifiers.
pub const MAX_REFERENCE_RESPONSE_BYTES: usize =
    ferrex_core::api::types::media_references::MEDIA_REFERENCES_MAX_RESPONSE_BYTES;
#[derive(Debug, Clone)]
pub struct ReferenceHydrationRequest {
    pub request_id: Uuid,
    pub authority: crate::content_access::ContentAccessReceipt,
    pub media_ids: Vec<MediaID>,
}
#[derive(Debug, Clone)]
pub struct HydratedReference {
    pub media_id: MediaID,
    pub library_id: Option<LibraryId>,
    pub media: Option<Media>,
}
#[derive(Debug, Clone)]
pub struct ReferenceHydrationResponse {
    pub request_id: Uuid,
    pub authority: crate::content_access::ContentAccessReceipt,
    pub items: Vec<HydratedReference>,
    /// A decoded response can wait in the UI queue across logout/login.
    /// Real transport responses retain this opaque process-local fence.
    pub session_fence: Option<ReferenceSessionFence>,
}

#[derive(Clone)]
pub struct ReferenceSessionFence {
    client: crate::ApiClient,
    lineage: crate::api_client::NativeLineage,
}
impl std::fmt::Debug for ReferenceSessionFence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReferenceSessionFence")
    }
}
pub fn same_authority(
    left: &ContentAccessSnapshot,
    right: &ContentAccessSnapshot,
) -> bool {
    left.account_id == right.account_id
        && left.server_id == right.server_id
        && left.policy_revision == right.policy_revision
        && left.corpus_revision == right.corpus_revision
        && left.permitted_library_ids.iter().collect::<HashSet<_>>()
            == right.permitted_library_ids.iter().collect::<HashSet<_>>()
}
impl ReferenceHydrationRequest {
    pub fn validate(&self) -> RepositoryResult<()> {
        if self.media_ids.is_empty()
            || self.media_ids.len() > MAX_REFERENCE_HYDRATION
            || self.media_ids.iter().copied().collect::<HashSet<_>>().len()
                != self.media_ids.len()
            || !self.authority.is_current(crate::content_access::now())
        {
            return Err(RepositoryError::QueryFailed(
                "Invalid metadata request".into(),
            ));
        }
        Ok(())
    }
    pub fn validate_response(
        &self,
        response: &ReferenceHydrationResponse,
    ) -> RepositoryResult<()> {
        self.validate()?;
        if response.request_id != self.request_id
            || !same_authority(&self.authority, &response.authority)
            || !response.authority.is_current(crate::content_access::now())
            || response.items.len() != self.media_ids.len()
            || response.session_fence.as_ref().is_some_and(|f| {
                f.client
                    .check_native_lineage(
                        &f.lineage,
                        crate::history::Delivery::ReadOnly,
                    )
                    .is_err()
            })
        {
            return Err(RepositoryError::QueryFailed(
                "Metadata response belongs to a different request or authority"
                    .into(),
            ));
        }
        let mut seen = HashSet::new();
        for (expected_id, item) in self.media_ids.iter().zip(&response.items) {
            if expected_id != &item.media_id || !seen.insert(item.media_id) {
                return Err(RepositoryError::QueryFailed(
                    "Metadata response has an unexpected identity".into(),
                ));
            }
            if let Some(media) = &item.media {
                let library = match media {
                    Media::Movie(m) => m.library_id,
                    Media::Series(m) => m.library_id,
                    Media::Season(m) => m.library_id,
                    Media::Episode(m) => m.library_id,
                };
                if media.media_id() != item.media_id
                    || item.library_id != Some(library)
                    || !self.authority.permitted_library_ids.contains(&library)
                {
                    return Err(RepositoryError::QueryFailed(
                        "Metadata response has an incorrect type or owner"
                            .into(),
                    ));
                }
            } else if item.library_id.is_some() {
                return Err(RepositoryError::QueryFailed(
                    "Unavailable metadata must not disclose an owner".into(),
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "media_references_tests.rs"]
mod tests;

impl crate::ApiClient {
    /// The captured lineage and URL cannot follow a queued read into another
    /// login. The original grant is retained; the response never renews it.
    pub fn hydrate_media_references(
        &self,
        request: ReferenceHydrationRequest,
    ) -> impl std::future::Future<
        Output = RepositoryResult<ReferenceHydrationResponse>,
    > + Send
    + 'static {
        let lineage = self.capture_native_lineage();
        let client = self.clone();
        async move {
            use ferrex_core::api::{routes::v1, types::media_references::*};
            request.validate()?;
            let lineage = lineage.map_err(|_| {
                RepositoryError::QueryFailed(
                    "Metadata session unavailable".into(),
                )
            })?;
            let expected = MediaReferenceAuthority {
                account_id: request.authority.account_id,
                server_id: request.authority.server_id,
                policy_revision: request.authority.policy_revision,
                corpus_revision: request.authority.corpus_revision,
            };
            let wire = ResolveMediaReferencesRequest {
                schema_version: 1,
                request_id: request.request_id,
                media_ids: request.media_ids.clone(),
                expected: Some(expected.clone()),
            };
            let bytes = serde_json::to_vec(&wire).map_err(|_| {
                RepositoryError::QueryFailed("Invalid metadata request".into())
            })?;
            let response: ResolveMediaReferencesResponse = client
                .native_request_bounded(
                    &lineage,
                    reqwest::Method::POST,
                    v1::media::RESOLVE_REFERENCES,
                    &[],
                    Some(&bytes),
                    false,
                    MAX_REFERENCE_RESPONSE_BYTES,
                )
                .await
                .map_err(|_| {
                    RepositoryError::QueryFailed(
                        "Metadata read unavailable".into(),
                    )
                })?;
            if response.schema_version != 1 || response.authority != expected {
                return Err(RepositoryError::QueryFailed(
                    "Metadata authority changed".into(),
                ));
            }
            let result = ReferenceHydrationResponse {
                request_id: response.request_id,
                authority: request.authority.clone(),
                session_fence: Some(ReferenceSessionFence { client, lineage }),
                items: response
                    .items
                    .into_iter()
                    .map(|item| HydratedReference {
                        media_id: item.media_id,
                        library_id: item.library_id,
                        media: item.reference,
                    })
                    .collect(),
            };
            request.validate_response(&result)?;
            Ok(result)
        }
    }
}
