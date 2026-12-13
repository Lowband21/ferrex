//! A saved browse query starts from a successfully answered, single-library
//! catalog request. The preview must reproduce the whole order, even when
//! the host displays only the first window.
use super::{
    authoring::{
        CollectionAuthoring, CollectionEditBase, CollectionEditKind, command,
        title,
    },
    write::CollectionWrite,
};
use crate::{
    ResponseError,
    feature::{
        FeatureGrant, FeatureMethod, FeatureRequest,
        FeatureRequestError as Error, id, json,
    },
    response,
};
use ferrex_api_types::{
    api::{
        routes::v1::collections as routes,
        types::{
            FilterIndicesRequest,
            collection_authoring::{
                BROWSE_MEMBER_LIMIT, BrowseCollectionInput,
                BrowseCollectionObservation, BrowseCollectionPreview,
                COLLECTION_AUTHORING_VERSION as VERSION,
                CollectionAuthoringAuthority, CreateBrowseCollectionRequest,
                PreviewBrowseCollectionRequest, UpdateBrowseCollectionRequest,
            },
        },
    },
    canonical::canonical_hash,
    types::{LibraryId, MediaID},
};
use serde_json::Value;
use uuid::Uuid;

const MAX_BYTES: usize = 1024 * 1024;

/// Evidence captured at catalog admission. Retain a digest and the 24-key
/// preview sample instead of copying an entire catalog across the bridge.
#[derive(Clone)]
pub struct CollectionBrowseCapture {
    pub(crate) account: Uuid,
    pub(crate) library: LibraryId,
    pub(crate) filters: FilterIndicesRequest,
    pub(crate) normalized: Value,
    pub(crate) authority: CollectionAuthoringAuthority,
    pub(crate) count: usize,
    pub(crate) hash: String,
    pub(crate) sample: Vec<MediaID>,
}

impl std::fmt::Debug for CollectionBrowseCapture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CollectionBrowseCapture")
            .field("count", &self.count)
            .finish_non_exhaustive()
    }
}

impl CollectionBrowseCapture {
    fn input(
        &self,
        authoring: &CollectionAuthoring,
    ) -> Result<BrowseCollectionInput, Error> {
        let caps = &authoring.caps;
        if authoring.grant.account_id != self.account.to_string()
            || !authoring
                .grant
                .permitted_libraries
                .contains(&self.library.0.to_string())
            || authoring.authority()? != self.authority
        {
            return Err(Error::Stale);
        }
        if !authoring.actions().browse
            || caps.max_query_members > BROWSE_MEMBER_LIMIT
            || self.count > caps.max_query_members
            || !self
                .filters
                .media_type
                .as_ref()
                .is_some_and(|k| caps.supported_media_types.contains(k))
            || !self
                .filters
                .sort
                .as_ref()
                .is_some_and(|s| caps.supported_sorts.contains(s))
            || (self.filters.search.is_some()
                && !caps
                    .supported_search_modes
                    .iter()
                    .any(|s| s == "exact_fields_v1"))
        {
            return Err(Error::Unsupported);
        }
        Ok(BrowseCollectionInput::LibraryControls {
            library_id: self.library,
            filters: self.filters.clone(),
        })
    }

    /// Preview under the negotiated server capabilities.
    pub fn preview(
        &self,
        authoring: &CollectionAuthoring,
    ) -> Result<FeatureRequest, Error> {
        FeatureRequest::new(
            FeatureMethod::Post,
            routes::BROWSE_PREVIEW,
            MAX_BYTES,
        )
        .with_body(&PreviewBrowseCollectionRequest {
            schema_version: VERSION,
            input: self.input(authoring)?,
        })
    }

    /// Reject even a well formed answer for a different catalog. A changed
    /// order requires the user to see a new catalog and request a new preview.
    pub fn confirmed(
        &self,
        authoring: &CollectionAuthoring,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<CollectionBrowseBase, ResponseError> {
        let input = self
            .input(authoring)
            .map_err(|_| ResponseError::Forbidden)?;
        let answer: BrowseCollectionPreview =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        if !answer.complete || answer.schema_version != VERSION {
            return Err(ResponseError::Malformed);
        }
        let observation = answer.observation;
        if observation.authority != self.authority
            || observation.member_count != self.count
            || observation.ordered_membership_hash != self.hash
            || self.sample != answer.sample
            || serde_json::to_value(&answer.normalized_query).ok().as_ref()
                != Some(&self.normalized)
            || canonical_hash(&answer.normalized_query)
                .map_err(|_| ResponseError::Malformed)?
                != observation.query_hash
        {
            return Err(ResponseError::Conflict { code: None });
        }
        Ok(CollectionBrowseBase {
            grant: authoring.grant.clone(),
            input,
            observation,
        })
    }
}

/// Server-confirmed query. Any update also needs a versioned personal query
/// base, never a collection ID supplied by a user or link.
pub struct CollectionBrowseBase {
    grant: FeatureGrant,
    input: BrowseCollectionInput,
    observation: BrowseCollectionObservation,
}

impl std::fmt::Debug for CollectionBrowseBase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CollectionBrowseBase")
            .finish_non_exhaustive()
    }
}

impl CollectionBrowseBase {
    /// Verified total for the confirmation sheet.
    pub fn count(&self) -> u32 {
        self.observation.member_count as u32
    }

    /// Prepare a create or conditional update, ready for journal admission.
    pub fn prepare(
        &self,
        grant: &FeatureGrant,
        operation: &str,
        name: &str,
        previous: Option<&CollectionEditBase>,
    ) -> Result<CollectionWrite, Error> {
        if &self.grant != grant {
            return Err(Error::Stale);
        }
        let title = title(name)?;
        let operation_id = id(operation)?;
        let input = self.input.clone();
        let expected_observation = self.observation.clone();
        if let Some(base) = previous {
            if base.authoring.grant != *grant
                || base.editing != CollectionEditKind::Browse
            {
                return Err(Error::Stale);
            }
            let request = UpdateBrowseCollectionRequest {
                schema_version: VERSION,
                operation_id,
                title,
                input,
                expected_observation,
                expected_revision: base.header.revision,
            };
            command(
                "update_browse",
                operation,
                Some(base.header.id.clone()),
                json(&request)?,
                grant,
            )
        } else {
            let request = CreateBrowseCollectionRequest {
                schema_version: VERSION,
                operation_id,
                title,
                input,
                expected_observation,
            };
            command("create_browse", operation, None, json(&request)?, grant)
        }
    }
}
