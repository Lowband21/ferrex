//! Login-scoped collection authoring. No automatic submission or receipt replay.
mod ordered;
use crate::history::{Delivery, HistoryError, HistoryFailure};
use crate::{ApiClient, api_client::NativeLineage};
use ferrex_core::api::routes::v1;
pub use ferrex_core::api::types::collection_authoring::*;
use ferrex_core::api::types::collections::CollectionId;
use ferrex_core::api::types::live_collections::LiveCollectionPolicyState;
use ferrex_model::MediaID;
use reqwest::Method;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

pub type AuthoringError = HistoryError;

#[derive(Clone)]
pub struct CollectionAuthoringSession {
    client: ApiClient,
    lineage: NativeLineage,
    account_id: Uuid,
    qualification_id: Uuid,
    authority: CollectionAuthoringAuthority,
    capabilities: CollectionAuthoringCapabilities,
}
impl std::fmt::Debug for CollectionAuthoringSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CollectionAuthoringSession")
            .finish_non_exhaustive()
    }
}

/// An immutable edit base issued by one native account/server qualification.
/// A plain shared DTO cannot establish this provenance.
#[derive(Debug, Clone)]
pub struct QualifiedCollectionEditSnapshot {
    snapshot: CollectionEditableSnapshot,
    qualification_id: Uuid,
    account_id: Uuid,
    origin: String,
    authority: CollectionAuthoringAuthority,
    collection_id: CollectionId,
}
impl QualifiedCollectionEditSnapshot {
    pub fn snapshot(&self) -> &CollectionEditableSnapshot {
        &self.snapshot
    }
}

impl ApiClient {
    /// Capture before polling: changing login cannot retarget queued work.
    pub fn collection_authoring_session(
        &self,
        account_id: Uuid,
        server_id: Uuid,
    ) -> impl std::future::Future<
        Output = Result<CollectionAuthoringSession, AuthoringError>,
    > + Send
    + 'static {
        let lineage = self.capture_native_lineage();
        let client = self.clone();
        async move {
            let lineage = lineage?;
            if account_id.is_nil() || server_id.is_nil() {
                return Err(HistoryError::local(
                    HistoryFailure::InvalidRequest,
                ));
            }
            let identity = client.native_identity(&lineage, account_id).await?;
            if identity.server_id != server_id {
                return Err(HistoryError::read(
                    HistoryFailure::IdentityChanged,
                ));
            }
            let capabilities: CollectionAuthoringCapabilities = client
                .native_request(
                    &lineage,
                    Method::GET,
                    v1::collections::AUTHORING_CAPABILITIES,
                    &[],
                    None,
                    false,
                )
                .await
                .map_err(|mut error| {
                    if matches!(error.status, Some(404 | 405 | 501)) {
                        error.failure = HistoryFailure::Unsupported;
                    }
                    error
                })?;
            if capabilities.schema_version != COLLECTION_AUTHORING_VERSION {
                return Err(HistoryError::read(HistoryFailure::Unsupported));
            }
            client.check_native_lineage(&lineage, Delivery::ReadOnly)?;
            Ok(CollectionAuthoringSession {
                client,
                lineage,
                account_id,
                qualification_id: Uuid::now_v7(),
                authority: CollectionAuthoringAuthority {
                    server_id,
                    policy_revision: identity.policy_revision,
                    corpus_revision: identity.corpus_revision,
                },
                capabilities,
            })
        }
    }
}

impl CollectionAuthoringSession {
    pub fn capabilities(&self) -> &CollectionAuthoringCapabilities {
        &self.capabilities
    }
    pub fn authority(&self) -> &CollectionAuthoringAuthority {
        &self.authority
    }
    pub fn account_id(&self) -> Uuid {
        self.account_id
    }

    pub async fn read(
        &self,
        id: CollectionId,
    ) -> Result<CollectionAuthoringState, AuthoringError> {
        let path = v1::collections::AUTHORING
            .replace("{collection_id}", &id.to_string());
        let result: CollectionAuthoringState = self
            .client
            .native_request(&self.lineage, Method::GET, &path, &[], None, false)
            .await?;
        if result.schema_version != COLLECTION_AUTHORING_VERSION
            || result.collection_id != id
            || result.authority != self.authority
        {
            return Err(HistoryError::read(HistoryFailure::Protocol));
        }
        Ok(result)
    }

    pub async fn snapshot(
        &self,
        id: CollectionId,
    ) -> Result<CollectionEditableSnapshot, AuthoringError> {
        if !self.capabilities.browse_query_v1
            && !self.capabilities.atomic_edit_v1
        {
            return Err(HistoryError::local(HistoryFailure::Unsupported));
        }
        let path = v1::collections::AUTHORING_MEMBERS
            .replace("{collection_id}", &id.to_string());
        let result: CollectionEditableSnapshot = self
            .client
            .native_request(&self.lineage, Method::GET, &path, &[], None, false)
            .await?;
        let live_version = match &result.state.definition {
            CollectionAuthoringDefinition::Live { version, .. }
            | CollectionAuthoringDefinition::LiveRestricted { version } => {
                Some(version)
            }
            _ => None,
        };
        let mut keys = std::collections::HashSet::new();
        if result.schema_version != COLLECTION_AUTHORING_VERSION
            || result.state.schema_version != COLLECTION_AUTHORING_VERSION
            || result.state.collection_id != id
            || result.state.authority != self.authority
            || result.observation.authority != result.state.authority
            || result.observation.definition_revision
                != result.state.definition_revision
            || result.observation.live_version.as_ref() != live_version
            || !result.complete
            || result.observation.member_count != result.items.len()
            || result.observation.ordered_membership_hash.is_empty()
            || result.items.iter().any(|member| {
                !keys.insert(&member.item_key)
                    || (member.availability
                        == CollectionEditableAvailability::Restricted
                        && (member.media_id.is_some()
                            || member.title.is_some()))
            })
        {
            return Err(HistoryError::read(HistoryFailure::Protocol));
        }
        Ok(result)
    }

    /// Reuses the existing complete, coherent, login-fenced members endpoint.
    pub async fn qualified_snapshot(
        &self,
        id: CollectionId,
    ) -> Result<QualifiedCollectionEditSnapshot, AuthoringError> {
        let snapshot = self.snapshot(id).await?;
        self.client
            .check_native_lineage(&self.lineage, Delivery::ReadOnly)?;
        Ok(QualifiedCollectionEditSnapshot {
            snapshot,
            qualification_id: self.qualification_id,
            account_id: self.account_id,
            origin: self.storage_origin()?,
            authority: self.authority.clone(),
            collection_id: id,
        })
    }

    pub async fn preview(
        &self,
        request: PreviewBrowseCollectionRequest,
    ) -> Result<BrowseCollectionPreview, AuthoringError> {
        self.require_browse(request.schema_version)?;
        let body = encode(&request)?;
        let result: BrowseCollectionPreview = self
            .client
            .native_request(
                &self.lineage,
                Method::POST,
                v1::collections::BROWSE_PREVIEW,
                &[],
                Some(&body),
                false,
            )
            .await?;
        if result.schema_version != COLLECTION_AUTHORING_VERSION
            || result.observation.authority != self.authority
            || result.sample.len() > result.observation.member_count
        {
            return Err(HistoryError::read(HistoryFailure::Protocol));
        }
        Ok(result)
    }

    /// Prepared immutable bytes are consumed on send, even when the outcome is unknown.
    /// The caller retains the operation ID and must explicitly read its receipt.
    pub fn prepare_create(
        &self,
        request: CreateBrowseCollectionRequest,
    ) -> Result<PreparedBrowseWrite, AuthoringError> {
        self.require_browse(request.schema_version)?;
        self.validate_observation(
            request.operation_id,
            &request.expected_observation,
        )?;
        Ok(PreparedBrowseWrite {
            session: self.clone(),
            kind: AuthoringWriteKind::Create,
            path: v1::collections::BROWSE_CREATE.into(),
            method: Method::POST,
            operation_id: request.operation_id,
            collection_id: None,
            base_revision: None,
            body: encode(&request)?,
        })
    }

    pub fn prepare_update(
        &self,
        id: CollectionId,
        request: UpdateBrowseCollectionRequest,
    ) -> Result<PreparedBrowseWrite, AuthoringError> {
        self.require_browse(request.schema_version)?;
        self.validate_observation(
            request.operation_id,
            &request.expected_observation,
        )?;
        Ok(PreparedBrowseWrite {
            session: self.clone(),
            kind: AuthoringWriteKind::Update,
            path: v1::collections::BROWSE_UPDATE
                .replace("{collection_id}", &id.to_string()),
            method: Method::PUT,
            operation_id: request.operation_id,
            collection_id: Some(id),
            base_revision: Some(request.expected_revision),
            body: encode(&request)?,
        })
    }

    /// Legacy preparation has no qualified membership context for new intent.
    pub fn prepare_edits(
        &self,
        id: CollectionId,
        request: SaveCollectionEditsRequest,
    ) -> Result<PreparedBrowseWrite, AuthoringError> {
        self.prepare_edits_inner(id, request, None)
    }

    pub fn prepare_edits_with_snapshot(
        &self,
        snapshot: &QualifiedCollectionEditSnapshot,
        request: SaveCollectionEditsRequest,
    ) -> Result<PreparedBrowseWrite, AuthoringError> {
        self.prepare_edits_inner(
            snapshot.collection_id,
            request,
            Some(snapshot),
        )
    }

    fn validate_qualified_snapshot(
        &self,
        id: CollectionId,
        qualified: &QualifiedCollectionEditSnapshot,
        request: &SaveCollectionEditsRequest,
    ) -> Result<(), AuthoringError> {
        if qualified.qualification_id != self.qualification_id
            || qualified.account_id != self.account_id
            || qualified.origin != self.storage_origin()?
            || qualified.authority != self.authority
            || qualified.collection_id != id
        {
            return Err(HistoryError::local(HistoryFailure::IdentityChanged));
        }
        // Private immutable construction has already checked completeness,
        // observation coherence, unique opaque keys and restricted redaction.
        let snapshot = qualified.snapshot();
        let matches_version =
            match (&snapshot.state.definition, &request.expected) {
                (
                    CollectionAuthoringDefinition::Manual,
                    CollectionEditVersion::Manual {
                        definition_revision,
                    },
                ) => *definition_revision == snapshot.state.definition_revision,
                (
                    CollectionAuthoringDefinition::Live { version, .. }
                    | CollectionAuthoringDefinition::LiveRestricted { version },
                    CollectionEditVersion::Live {
                        definition_revision,
                        version: expected,
                    },
                ) => {
                    *definition_revision == snapshot.state.definition_revision
                        && version == expected
                }
                _ => false,
            };
        if snapshot.state.collection_id != id
            || snapshot.state.authority != self.authority
            || !snapshot.complete
            || request.expected_observation != snapshot.observation
            || !matches_version
        {
            return Err(HistoryError::local(HistoryFailure::InvalidRequest));
        }
        Ok(())
    }

    fn prepare_edits_inner(
        &self,
        id: CollectionId,
        request: SaveCollectionEditsRequest,
        snapshot: Option<&QualifiedCollectionEditSnapshot>,
    ) -> Result<PreparedBrowseWrite, AuthoringError> {
        self.client
            .check_native_lineage(&self.lineage, Delivery::NotDispatched)?;
        let has_intent = request.live_order_intent.is_some();
        // New ranking and strict complete order are independent capabilities.
        if has_intent && !self.capabilities.live_order_intent_v1 {
            return Err(HistoryError::local(HistoryFailure::Unsupported));
        }
        if has_intent && snapshot.is_none() {
            return Err(HistoryError::local(HistoryFailure::InvalidRequest));
        }
        if let Some(snapshot) = snapshot {
            self.validate_qualified_snapshot(id, snapshot, &request)?;
        }
        let base = match &request.expected {
            CollectionEditVersion::Manual {
                definition_revision,
            } => *definition_revision,
            CollectionEditVersion::Live {
                definition_revision,
                version,
            } => {
                if (!has_intent && !self.capabilities.live_order_v1)
                    || request.expected_observation.live_version.as_ref()
                        != Some(version)
                {
                    return Err(HistoryError::local(
                        HistoryFailure::Unsupported,
                    ));
                }
                *definition_revision
            }
        };
        if !self.capabilities.atomic_edit_v1 {
            return Err(HistoryError::local(HistoryFailure::Unsupported));
        }
        if request.schema_version != COLLECTION_AUTHORING_VERSION
            || request.operation_id.is_nil()
            || request.expected_observation.authority != self.authority
            || request.expected_observation.definition_revision != base
            || request
                .expected_observation
                .ordered_membership_hash
                .is_empty()
            || request.edits.len() > self.capabilities.max_batch_edits.min(512)
        {
            return Err(HistoryError::local(HistoryFailure::InvalidRequest));
        }
        if has_intent {
            if request.expected_observation.member_count
                > self.capabilities.max_query_members
            {
                return Err(HistoryError::local(
                    HistoryFailure::InvalidRequest,
                ));
            }
            validate_live_order_intent(snapshot.unwrap().snapshot(), &request)?;
        }
        Ok(PreparedBrowseWrite {
            session: self.clone(),
            kind: AuthoringWriteKind::Edits,
            path: v1::collections::AUTHORING_EDITS
                .replace("{collection_id}", &id.to_string()),
            method: Method::POST,
            operation_id: request.operation_id,
            collection_id: Some(id),
            base_revision: Some(base),
            body: encode(&request)?,
        })
    }

    /// Rebind exact stored bytes only for the caller's explicit, journaled retry.
    /// The caller must check the receipt first; this method never dispatches.
    pub fn prepare_original_retry(
        &self,
        intent: &StoredAuthoringWrite,
    ) -> Result<PreparedBrowseWrite, AuthoringError> {
        intent.validate()?;
        self.client
            .check_native_lineage(&self.lineage, Delivery::NotDispatched)?;
        if intent.account_id != self.account_id
            || intent.server_id != self.authority.server_id
            || intent.origin != self.storage_origin()?
        {
            return Err(HistoryError::local(HistoryFailure::IdentityChanged));
        }
        let (path, method) = match intent.kind {
            AuthoringWriteKind::Create if self.capabilities.browse_query_v1 => {
                (v1::collections::BROWSE_CREATE.to_owned(), Method::POST)
            }
            AuthoringWriteKind::Update if self.capabilities.browse_query_v1 => {
                (
                    v1::collections::BROWSE_UPDATE.replace(
                        "{collection_id}",
                        &intent
                            .collection_id
                            .ok_or_else(|| {
                                HistoryError::local(
                                    HistoryFailure::InvalidRequest,
                                )
                            })?
                            .to_string(),
                    ),
                    Method::PUT,
                )
            }
            AuthoringWriteKind::Edits if self.capabilities.atomic_edit_v1 => (
                v1::collections::AUTHORING_EDITS.replace(
                    "{collection_id}",
                    &intent
                        .collection_id
                        .ok_or_else(|| {
                            HistoryError::local(HistoryFailure::InvalidRequest)
                        })?
                        .to_string(),
                ),
                Method::POST,
            ),
            _ => return Err(HistoryError::local(HistoryFailure::Unsupported)),
        };
        Ok(PreparedBrowseWrite {
            session: self.clone(),
            kind: intent.kind,
            path,
            method,
            operation_id: intent.operation_id,
            collection_id: intent.collection_id,
            base_revision: intent.base_revision,
            body: intent.body.clone(),
        })
    }

    /// Explicit readback only. Reopening a saved intent never dispatches it.
    pub async fn receipt_for(
        &self,
        intent: &StoredAuthoringWrite,
    ) -> Result<CollectionAuthoringReceipt, AuthoringError> {
        intent.validate()?;
        if intent.account_id != self.account_id
            || intent.server_id != self.authority.server_id
            || intent.origin != self.storage_origin()?
        {
            return Err(HistoryError::read(HistoryFailure::IdentityChanged));
        }
        let result = self.receipt(intent.operation_id).await?;
        intent.validate_receipt(&result, Delivery::ReadOnly)?;
        Ok(result)
    }

    pub fn storage_origin(&self) -> Result<String, AuthoringError> {
        crate::ApiClient::normalize_scope(self.client.scope_key())
            .map_err(|_| HistoryError::local(HistoryFailure::InvalidRequest))
    }

    pub async fn receipt(
        &self,
        operation_id: Uuid,
    ) -> Result<CollectionAuthoringReceipt, AuthoringError> {
        if operation_id.is_nil() {
            return Err(HistoryError::local(HistoryFailure::InvalidRequest));
        }
        let path = v1::collections::AUTHORING_OPERATION
            .replace("{operation_id}", &operation_id.to_string());
        let result: CollectionAuthoringReceipt = self
            .client
            .native_request(&self.lineage, Method::GET, &path, &[], None, false)
            .await?;
        validate_receipt(&result, operation_id, Delivery::ReadOnly)?;
        Ok(result)
    }

    fn require_browse(&self, version: u16) -> Result<(), AuthoringError> {
        self.client
            .check_native_lineage(&self.lineage, Delivery::NotDispatched)?;
        if version != COLLECTION_AUTHORING_VERSION
            || !self.capabilities.browse_query_v1
        {
            return Err(HistoryError::local(HistoryFailure::Unsupported));
        }
        Ok(())
    }
    fn validate_observation(
        &self,
        operation: Uuid,
        observation: &BrowseCollectionObservation,
    ) -> Result<(), AuthoringError> {
        if operation.is_nil()
            || observation.authority != self.authority
            || observation.query_hash.is_empty()
            || observation.ordered_membership_hash.is_empty()
            || observation.member_count > self.capabilities.max_query_members
        {
            return Err(HistoryError::local(HistoryFailure::InvalidRequest));
        }
        Ok(())
    }
}

#[derive(PartialEq, Eq, Hash)]
enum KnownOrderIdentity {
    Media(MediaID),
    Opaque(ferrex_core::api::types::collections::CollectionMemberKey),
}

fn validate_live_order_intent(
    snapshot: &CollectionEditableSnapshot,
    request: &SaveCollectionEditsRequest,
) -> Result<(), AuthoringError> {
    let invalid = || HistoryError::local(HistoryFailure::InvalidRequest);
    if !matches!(
        &snapshot.state.definition,
        CollectionAuthoringDefinition::Live {
            policy: LiveCollectionPolicyState::Configured { .. },
            ..
        }
    ) {
        return Err(HistoryError::local(HistoryFailure::Unsupported));
    }
    let Some(LiveOrderIntent::SurvivorsThenAppendV1 { keys }) =
        &request.live_order_intent
    else {
        return Err(invalid());
    };
    if request.order.is_some()
        || keys.len() > BROWSE_MEMBER_LIMIT
        || snapshot.items.len() > BROWSE_MEMBER_LIMIT
        || request
            .title
            .as_ref()
            .is_some_and(|v| v.trim().is_empty() || v.len() > 512)
    {
        return Err(invalid());
    }
    let existing: HashMap<_, _> = snapshot
        .items
        .iter()
        .map(|m| (&m.item_key, m.media_id))
        .collect();
    let mut added = HashMap::new();
    let supported = |id: &MediaID| {
        !id.as_uuid().is_nil()
            && matches!(id, MediaID::Movie(_) | MediaID::Episode(_))
    };
    for edit in &request.edits {
        match edit {
            CollectionEdit::Add {
                client_key,
                media_id,
                title_override,
            } => {
                if client_key.trim().is_empty()
                    || client_key.len() > 128
                    || title_override.is_some()
                    || !supported(media_id)
                    || added.insert(client_key, *media_id).is_some()
                {
                    return Err(invalid());
                }
            }
            CollectionEdit::Remove { item_key } => {
                if !existing.contains_key(item_key) {
                    return Err(invalid());
                }
            }
            CollectionEdit::ClearOverlay { media_id } => {
                if !supported(media_id) {
                    return Err(invalid());
                }
            }
        }
    }
    let mut known: HashSet<_> = snapshot
        .items
        .iter()
        .map(|m| {
            m.media_id
                .map(KnownOrderIdentity::Media)
                .unwrap_or_else(|| {
                    KnownOrderIdentity::Opaque(m.item_key.clone())
                })
        })
        .collect();
    known.extend(added.values().copied().map(KnownOrderIdentity::Media));
    let mut ranked = HashSet::new();
    // Resolve against the original base and Add aliases before any pruning.
    // Excluded/Cleared keys stay valid; opaque keys are never decoded or guessed.
    for key in keys {
        let identity = match key {
            CollectionEditKey::Existing { item_key } => {
                let media = existing.get(item_key).ok_or_else(invalid)?;
                media.map(KnownOrderIdentity::Media).unwrap_or_else(|| {
                    KnownOrderIdentity::Opaque(item_key.clone())
                })
            }
            CollectionEditKey::Added { client_key } => {
                KnownOrderIdentity::Media(
                    *added.get(client_key).ok_or_else(invalid)?,
                )
            }
        };
        if !ranked.insert(identity) {
            return Err(invalid());
        }
    }
    // Do not predict generated survivors, capacity, eligibility or new members.
    if ranked != known {
        return Err(invalid());
    }
    Ok(())
}

pub struct PreparedBrowseWrite {
    session: CollectionAuthoringSession,
    kind: AuthoringWriteKind,
    path: String,
    method: Method,
    operation_id: Uuid,
    collection_id: Option<CollectionId>,
    base_revision: Option<u64>,
    body: Vec<u8>,
}
impl std::fmt::Debug for PreparedBrowseWrite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedBrowseWrite")
            .field("operation_id", &self.operation_id)
            .finish_non_exhaustive()
    }
}
impl PreparedBrowseWrite {
    /// Exact credential-free bytes, captured before any dispatch.
    pub fn stored_intent(
        &self,
    ) -> Result<StoredAuthoringWrite, AuthoringError> {
        let intent = StoredAuthoringWrite {
            version: 1,
            origin: self.session.storage_origin()?,
            server_id: self.session.authority.server_id,
            account_id: self.session.account_id,
            kind: self.kind,
            operation_id: self.operation_id,
            collection_id: self.collection_id,
            base_revision: self.base_revision,
            body: self.body.clone(),
        };
        intent.validate()?;
        Ok(intent)
    }
    pub fn operation_id(&self) -> Uuid {
        self.operation_id
    }
    pub async fn send(
        self,
    ) -> Result<CollectionAuthoringReceipt, AuthoringError> {
        let intent = self.stored_intent()?;
        let result: CollectionAuthoringReceipt = self
            .session
            .client
            .native_request(
                &self.session.lineage,
                self.method,
                &self.path,
                &[],
                Some(&self.body),
                true,
            )
            .await?;
        intent.validate_receipt(&result, Delivery::Uncertain)?;
        if self
            .collection_id
            .is_some_and(|id| result.collection_id != id)
            || result.base_revision != self.base_revision
        {
            return Err(HistoryError::new(
                HistoryFailure::Protocol,
                Delivery::Uncertain,
            ));
        }
        Ok(result)
    }
}
#[derive(
    Debug, Clone, Copy, serde::Serialize, serde::Deserialize, PartialEq, Eq,
)]
#[serde(rename_all = "snake_case")]
pub enum AuthoringWriteKind {
    Create,
    Update,
    Edits,
}

/// An immutable write identity, never credentials or an automatically replayable task.
#[derive(Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StoredAuthoringWrite {
    version: u16,
    origin: String,
    server_id: Uuid,
    account_id: Uuid,
    kind: AuthoringWriteKind,
    operation_id: Uuid,
    collection_id: Option<CollectionId>,
    base_revision: Option<u64>,
    body: Vec<u8>,
}
impl std::fmt::Debug for StoredAuthoringWrite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredAuthoringWrite")
            .field("operation_id", &self.operation_id)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}
impl StoredAuthoringWrite {
    pub fn operation_id(&self) -> Uuid {
        self.operation_id
    }
    pub fn collection_id(&self) -> Option<CollectionId> {
        self.collection_id
    }
    pub fn origin(&self) -> &str {
        &self.origin
    }
    pub fn server_id(&self) -> Uuid {
        self.server_id
    }
    pub fn account_id(&self) -> Uuid {
        self.account_id
    }
    pub fn request_bytes(&self) -> &[u8] {
        &self.body
    }
    pub fn validate(&self) -> Result<(), AuthoringError> {
        let invalid = || HistoryError::local(HistoryFailure::InvalidRequest);
        if self.version != 1
            || self.operation_id.is_nil()
            || self.account_id.is_nil()
            || self.server_id.is_nil()
            || self.body.len() > 1024 * 1024
        {
            return Err(invalid());
        }
        let origin =
            reqwest::Url::parse(&self.origin).map_err(|_| invalid())?;
        if !origin.username().is_empty()
            || origin.password().is_some()
            || origin.query().is_some()
            || origin.fragment().is_some()
            || !matches!(origin.scheme(), "http" | "https")
        {
            return Err(invalid());
        }
        let (version, operation, authority, base, target) = match self.kind {
            AuthoringWriteKind::Create => {
                let r: CreateBrowseCollectionRequest =
                    serde_json::from_slice(&self.body)
                        .map_err(|_| invalid())?;
                (
                    r.schema_version,
                    r.operation_id,
                    r.expected_observation.authority,
                    None,
                    false,
                )
            }
            AuthoringWriteKind::Update => {
                let r: UpdateBrowseCollectionRequest =
                    serde_json::from_slice(&self.body)
                        .map_err(|_| invalid())?;
                (
                    r.schema_version,
                    r.operation_id,
                    r.expected_observation.authority,
                    Some(r.expected_revision),
                    true,
                )
            }
            AuthoringWriteKind::Edits => {
                let r: SaveCollectionEditsRequest =
                    serde_json::from_slice(&self.body)
                        .map_err(|_| invalid())?;
                let base = match r.expected {
                    CollectionEditVersion::Manual {
                        definition_revision,
                    }
                    | CollectionEditVersion::Live {
                        definition_revision,
                        ..
                    } => definition_revision,
                };
                if r.expected_observation.definition_revision != base {
                    return Err(invalid());
                }
                (
                    r.schema_version,
                    r.operation_id,
                    r.expected_observation.authority,
                    Some(base),
                    true,
                )
            }
        };
        if version != COLLECTION_AUTHORING_VERSION
            || operation != self.operation_id
            || authority.server_id != self.server_id
            || base != self.base_revision
            || target != self.collection_id.is_some()
        {
            return Err(invalid());
        }
        Ok(())
    }
    pub fn expected_payload_hash(
        &self,
    ) -> Result<Option<String>, AuthoringError> {
        use ferrex_core::application::lab_selection::canonical_hash;
        let invalid = || HistoryError::local(HistoryFailure::InvalidRequest);
        match self.kind {
            AuthoringWriteKind::Create => {
                let r: CreateBrowseCollectionRequest =
                    serde_json::from_slice(&self.body)
                        .map_err(|_| invalid())?;
                canonical_hash(&("create_browse", r))
                    .map(Some)
                    .map_err(|_| invalid())
            }
            AuthoringWriteKind::Update => {
                let r: UpdateBrowseCollectionRequest =
                    serde_json::from_slice(&self.body)
                        .map_err(|_| invalid())?;
                canonical_hash(&(
                    "update_browse",
                    self.collection_id.ok_or_else(invalid)?,
                    r,
                ))
                .map(Some)
                .map_err(|_| invalid())
            }
            AuthoringWriteKind::Edits => {
                let r: SaveCollectionEditsRequest =
                    serde_json::from_slice(&self.body)
                        .map_err(|_| invalid())?;
                canonical_hash(&(
                    "collection_edits_v1",
                    self.collection_id.ok_or_else(invalid)?,
                    r,
                ))
                .map(Some)
                .map_err(|_| invalid())
            }
        }
    }
    pub fn validate_receipt(
        &self,
        receipt: &CollectionAuthoringReceipt,
        delivery: Delivery,
    ) -> Result<(), AuthoringError> {
        validate_receipt(receipt, self.operation_id, delivery)?;
        if self
            .expected_payload_hash()?
            .is_some_and(|hash| hash != receipt.payload_hash)
        {
            return Err(HistoryError::new(HistoryFailure::Protocol, delivery));
        }
        if self
            .collection_id
            .is_some_and(|id| id != receipt.collection_id)
            || self.base_revision != receipt.base_revision
        {
            return Err(HistoryError::new(HistoryFailure::Protocol, delivery));
        }
        Ok(())
    }
}

fn encode(value: &impl serde::Serialize) -> Result<Vec<u8>, AuthoringError> {
    let body = serde_json::to_vec(value)
        .map_err(|_| HistoryError::local(HistoryFailure::InvalidRequest))?;
    if body.len() > 1024 * 1024 {
        return Err(HistoryError::local(HistoryFailure::InvalidRequest));
    }
    Ok(body)
}
fn validate_receipt(
    receipt: &CollectionAuthoringReceipt,
    operation: Uuid,
    delivery: Delivery,
) -> Result<(), AuthoringError> {
    if receipt.schema_version != COLLECTION_AUTHORING_VERSION
        || receipt.operation_id != operation
        || receipt.payload_hash.is_empty()
        || receipt.definition_hash.is_empty()
        || receipt.membership_hash.is_empty()
    {
        return Err(HistoryError::new(HistoryFailure::Protocol, delivery));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::domain::content_access::ContentAccessSnapshot;
    use ferrex_core::{
        player_prelude::AuthToken,
        query::types::{MediaFilters, SortCriteria},
    };
    use serde_json::{Value, json};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
        time::{Duration, Instant},
    };
    const ACCOUNT: Uuid = Uuid::from_u128(1);
    const SERVER: Uuid = Uuid::from_u128(2);

    fn fixture(
        enabled: bool,
        last: Option<Option<(u16, Value)>>,
    ) -> (String, thread::JoinHandle<Vec<String>>) {
        let capabilities = json!({"schema_version":1,"browse_query_v1":enabled,"atomic_edit_v1":false,"live_order_v1":false,"supported_media_types":[],"supported_sorts":[],"supported_search_modes":[],"max_query_members":100,"max_batch_edits":0});
        let mut replies = qualification_replies(capabilities);
        if let Some(last) = last {
            replies.push(last);
        }
        fixture_replies(replies)
    }
    fn qualification_replies(capabilities: Value) -> Vec<Option<(u16, Value)>> {
        let now = chrono::Utc::now();
        let identity = ContentAccessSnapshot {
            account_id: ACCOUNT,
            server_id: SERVER,
            policy_revision: 1,
            corpus_revision: 2,
            permitted_library_ids: vec![],
            verified_at: now,
            expires_at: now + chrono::Duration::hours(1),
        };
        vec![
            Some((200, json!({"status":"success","data":identity}))),
            Some((200, json!({"status":"success","data":capabilities}))),
        ]
    }
    fn fixture_replies(
        replies: Vec<Option<(u16, Value)>>,
    ) -> (String, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let join = thread::spawn(move || {
            let mut requests = Vec::new();
            for reply in replies {
                let deadline = Instant::now() + Duration::from_secs(8);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error)
                            if error.kind()
                                == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            thread::sleep(Duration::from_millis(5))
                        }
                        Err(error) => panic!("fixture accept failed: {error}"),
                    }
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                loop {
                    let mut buf = [0; 4096];
                    let count = stream.read(&mut buf).unwrap();
                    assert!(count > 0);
                    bytes.extend_from_slice(&buf[..count]);
                    if let Some(end) =
                        bytes.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        let header = String::from_utf8_lossy(&bytes[..end]);
                        let length = header
                            .lines()
                            .find_map(|line| {
                                line.to_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|v| {
                                        v.trim().parse::<usize>().ok()
                                    })
                            })
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                requests.push(String::from_utf8(bytes).unwrap());
                if let Some((status, value)) = reply {
                    let body = value.to_string();
                    write!(stream,"HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
                }
            }
            requests
        });
        (url, join)
    }
    async fn client(url: String) -> ApiClient {
        let client = ApiClient::new(url);
        client
            .set_token(Some(AuthToken {
                access_token: "fixture".into(),
                refresh_token: "fixture".into(),
                expires_in: 3600,
                session_id: None,
                device_session_id: None,
                user_id: None,
                scope: Default::default(),
            }))
            .await;
        client
    }
    fn request(
        session: &CollectionAuthoringSession,
    ) -> CreateBrowseCollectionRequest {
        CreateBrowseCollectionRequest {
            schema_version: 1,
            operation_id: Uuid::from_u128(3),
            title: "Applied query".into(),
            input: BrowseCollectionInput::Expression {
                query: CollectionBrowseQuery {
                    filters: MediaFilters::default(),
                    search: None,
                    expression: None,
                    sort: SortCriteria::default(),
                },
            },
            expected_observation: BrowseCollectionObservation {
                query_hash: "query".into(),
                authority: session.authority.clone(),
                ordered_membership_hash: "ordered".into(),
                member_count: 2,
            },
        }
    }
    #[tokio::test]
    async fn disabled_capability_is_not_a_write_grant() {
        let (url, server) = fixture(false, None);
        let client = client(url).await;
        let session = client
            .collection_authoring_session(ACCOUNT, SERVER)
            .await
            .unwrap();
        assert!(!session.capabilities().browse_query_v1);
        let error = session.prepare_create(request(&session)).err().unwrap();
        assert_eq!(error.failure, HistoryFailure::Unsupported);
        assert_eq!(error.delivery, Delivery::NotDispatched);
        assert_eq!(server.join().unwrap().len(), 2);
    }
    #[tokio::test]
    async fn logout_fences_prepared_write_before_dispatch() {
        let (url, server) = fixture(true, None);
        let client = client(url).await;
        let session = client
            .collection_authoring_session(ACCOUNT, SERVER)
            .await
            .unwrap();
        let prepared = session.prepare_create(request(&session)).unwrap();
        client.set_token(None).await;
        let error = prepared.send().await.unwrap_err();
        assert_eq!(error.failure, HistoryFailure::IdentityChanged);
        assert_eq!(error.delivery, Delivery::NotDispatched);
        assert_eq!(server.join().unwrap().len(), 2);
    }
    #[tokio::test]
    async fn conflict_and_lost_response_keep_distinct_delivery_without_replay()
    {
        for (reply, expected) in [
            (Some((409, json!({"error":"stale"}))), Delivery::Rejected),
            (None, Delivery::Uncertain),
        ] {
            let (url, server) = fixture(true, Some(reply));
            let client = client(url).await;
            let session = client
                .collection_authoring_session(ACCOUNT, SERVER)
                .await
                .unwrap();
            let request = request(&session);
            let expected_body = serde_json::to_value(&request).unwrap();
            let error = session
                .prepare_create(request)
                .unwrap()
                .send()
                .await
                .unwrap_err();
            assert_eq!(error.delivery, expected);
            let requests = server.join().unwrap();
            assert_eq!(requests.len(), 3);
            assert!(
                requests[2].starts_with("POST /api/v1/collections/browse ")
            );
            let body = requests[2].split_once("\r\n\r\n").unwrap().1;
            assert_eq!(
                serde_json::from_str::<Value>(body).unwrap(),
                expected_body
            );
        }
    }
    #[tokio::test]
    async fn snapshot_preserves_opaque_keys_and_rejects_incoherent_or_leaking_reads()
     {
        let id: CollectionId = Uuid::from_u128(7).into();
        let authority =
            json!({"server_id":SERVER,"policy_revision":1,"corpus_revision":2});
        let version = json!({"policy":1,"membership":2,"overlay":3});
        let valid = json!({"schema_version":1,
            "state":{"schema_version":1,"collection_id":id,"definition_revision":4,"title":"Saved", "definition":{"kind":"live_restricted","version":version},"authority":authority},
            "observation":{"definition_revision":4,"authority":authority,"live_version":version,"ordered_membership_hash":"ordered","member_count":1},
            "items":[{"item_key":"opaque-no-media-id","position":0,"media_id":null,"title":null,"availability":"restricted"}],"complete":true});
        for case in 0..4 {
            let mut snapshot = valid.clone();
            match case {
                1 => snapshot["observation"]["definition_revision"] = json!(3),
                2 => snapshot["items"][0]["title"] = json!("must not leak"),
                3 => snapshot["complete"] = json!(false),
                _ => {}
            }
            let (url, server) = fixture(
                true,
                Some(Some((200, json!({"status":"success","data":snapshot})))),
            );
            let client = client(url).await;
            let session = client
                .collection_authoring_session(ACCOUNT, SERVER)
                .await
                .unwrap();
            let result = session.snapshot(id).await;
            if case == 0 {
                let result = result.unwrap();
                assert_eq!(
                    result.items[0].item_key.to_string(),
                    "opaque-no-media-id"
                );
                assert!(result.items[0].media_id.is_none());
                assert!(matches!(
                    result.state.definition,
                    CollectionAuthoringDefinition::LiveRestricted { .. }
                ));
            } else {
                assert_eq!(
                    result.unwrap_err().failure,
                    HistoryFailure::Protocol
                );
            }
            let requests = server.join().unwrap();
            assert!(requests[2].starts_with(&format!(
                "GET /api/v1/collections/{id}/authoring-members "
            )));
        }
    }
    const COLLECTION: Uuid = Uuid::from_u128(7);
    fn live_caps(intent: bool, strict: bool) -> Value {
        json!({"schema_version":1,"browse_query_v1":false,"atomic_edit_v1":true,
            "live_order_v1":strict,"live_order_intent_v1":intent,
            "supported_media_types":[],"supported_sorts":[],"supported_search_modes":[],
            "max_query_members":100,"max_batch_edits":512})
    }
    fn live_snapshot() -> CollectionEditableSnapshot {
        use ferrex_core::api::types::semantic_discovery::DiscoveryPipelineOptions;
        serde_json::from_value(json!({"schema_version":1,
            "state":{"schema_version":1,"collection_id":COLLECTION,"definition_revision":4,
                "title":"Live","authority":{"server_id":SERVER,"policy_revision":1,"corpus_revision":2},
                "definition":{"kind":"live","version":{"policy":1,"membership":2,"overlay":3},
                    "policy":{"state":"configured","policy":{"discovery":{
                        "request_id":Uuid::from_u128(9),"pipeline":DiscoveryPipelineOptions::default(),
                        "prompt":"Copper","language":null},"refresh_interval_minutes":60,"automatic":false}},
                    "pinned":[],"excluded":[],"order":[]}},
            "observation":{"definition_revision":4,
                "authority":{"server_id":SERVER,"policy_revision":1,"corpus_revision":2},
                "live_version":{"policy":1,"membership":2,"overlay":3},
                "ordered_membership_hash":"ordered","member_count":2},
            "items":[{"item_key":"known","position":0,"media_id":{"Movie":Uuid::from_u128(10)},"title":"Known","availability":"available"},
                {"item_key":"opaque","position":1,"media_id":null,"title":null,"availability":"restricted"}],
            "complete":true})).unwrap()
    }
    fn existing(key: &str) -> CollectionEditKey {
        CollectionEditKey::Existing {
            item_key: key.to_owned().into(),
        }
    }
    fn added(key: &str) -> CollectionEditKey {
        CollectionEditKey::Added {
            client_key: key.to_owned(),
        }
    }
    fn live_request(
        snapshot: &CollectionEditableSnapshot,
    ) -> SaveCollectionEditsRequest {
        SaveCollectionEditsRequest {
            schema_version: 1,
            operation_id: Uuid::from_u128(3),
            expected: CollectionEditVersion::Live {
                definition_revision: 4,
                version: snapshot.observation.live_version.unwrap(),
            },
            expected_observation: snapshot.observation.clone(),
            title: None,
            duplicate_policy: None,
            edits: vec![
                CollectionEdit::Remove {
                    item_key: "opaque".to_owned().into(),
                },
                CollectionEdit::ClearOverlay {
                    media_id: MediaID::Movie(Uuid::from_u128(10).into()),
                },
                CollectionEdit::Add {
                    client_key: "new".into(),
                    media_id: MediaID::Episode(Uuid::from_u128(11).into()),
                    title_override: None,
                },
                CollectionEdit::ClearOverlay {
                    media_id: MediaID::Episode(Uuid::from_u128(11).into()),
                },
            ],
            order: None,
            live_order_intent: Some(LiveOrderIntent::SurvivorsThenAppendV1 {
                keys: vec![existing("opaque"), added("new"), existing("known")],
            }),
        }
    }
    fn snapshot_reply(
        snapshot: &CollectionEditableSnapshot,
    ) -> Option<(u16, Value)> {
        Some((200, json!({"status":"success","data":snapshot})))
    }
    fn keys_mut(
        request: &mut SaveCollectionEditsRequest,
    ) -> &mut Vec<CollectionEditKey> {
        let Some(LiveOrderIntent::SurvivorsThenAppendV1 { keys }) =
            &mut request.live_order_intent
        else {
            panic!()
        };
        keys
    }
    #[tokio::test]
    async fn qualified_intent_binds_qualification_and_login_without_dispatch() {
        let snapshot = live_snapshot();
        let mut replies = qualification_replies(live_caps(true, false));
        replies.push(snapshot_reply(&snapshot));
        replies.extend(qualification_replies(live_caps(true, false)));
        let (url, server) = fixture_replies(replies);
        let client = client(url).await;
        let first = client
            .collection_authoring_session(ACCOUNT, SERVER)
            .await
            .unwrap();
        let qualified =
            first.qualified_snapshot(COLLECTION.into()).await.unwrap();
        let request = live_request(qualified.snapshot());
        let prepared = first
            .clone()
            .prepare_edits_with_snapshot(&qualified, request.clone())
            .unwrap();
        assert!(serde_json::from_slice::<Value>(&prepared.body).unwrap()["live_order_intent"].is_object());
        assert_eq!(
            first
                .prepare_edits(COLLECTION.into(), request.clone())
                .unwrap_err()
                .failure,
            HistoryFailure::InvalidRequest
        );
        let second = client
            .collection_authoring_session(ACCOUNT, SERVER)
            .await
            .unwrap();
        assert_eq!(
            second
                .prepare_edits_with_snapshot(&qualified, request.clone())
                .unwrap_err()
                .failure,
            HistoryFailure::IdentityChanged
        );
        client.set_token(None).await;
        let error = first
            .prepare_edits_with_snapshot(&qualified, request)
            .unwrap_err();
        assert_eq!(
            (error.failure, error.delivery),
            (HistoryFailure::IdentityChanged, Delivery::NotDispatched)
        );
        assert_eq!(
            prepared.send().await.unwrap_err().delivery,
            Delivery::NotDispatched
        );
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 5);
        assert!(requests.iter().all(|r| r.starts_with("GET ")));
        assert!(requests[2].starts_with(&format!(
            "GET /api/v1/collections/{COLLECTION}/authoring-members "
        )));
    }
    #[tokio::test]
    async fn new_intent_capability_is_independent_and_missing_defaults_to_false()
     {
        for (intent, strict, missing) in [
            (true, false, false),
            (false, true, false),
            (false, false, true),
        ] {
            let mut caps = live_caps(intent, strict);
            if missing {
                caps.as_object_mut().unwrap().remove("live_order_intent_v1");
            }
            let mut replies = qualification_replies(caps);
            replies.push(snapshot_reply(&live_snapshot()));
            let (url, server) = fixture_replies(replies);
            let client = client(url).await;
            let session = client
                .collection_authoring_session(ACCOUNT, SERVER)
                .await
                .unwrap();
            let qualified =
                session.qualified_snapshot(COLLECTION.into()).await.unwrap();
            let request = live_request(qualified.snapshot());
            let result = session
                .prepare_edits_with_snapshot(&qualified, request.clone());
            assert_eq!(result.is_ok(), intent);
            if !intent {
                assert_eq!(
                    result.unwrap_err().failure,
                    HistoryFailure::Unsupported
                );
            }
            let mut legacy = request;
            legacy.live_order_intent = None;
            legacy.order = Some(vec![existing("known"), existing("opaque")]);
            assert_eq!(
                session.prepare_edits(COLLECTION.into(), legacy).is_ok(),
                strict
            );
            assert!(
                server.join().unwrap().iter().all(|r| r.starts_with("GET "))
            );
        }
    }
    #[tokio::test]
    async fn qualified_intent_refuses_other_kinds_unconfigured_and_wrong_collection()
     {
        for case in 0..5 {
            let mut snapshot = live_snapshot();
            match case {
                0 => {
                    snapshot.state.definition =
                        CollectionAuthoringDefinition::Manual
                }
                1 => {
                    snapshot.state.definition =
                        CollectionAuthoringDefinition::LiveRestricted {
                            version: snapshot.observation.live_version.unwrap(),
                        }
                }
                2 => {
                    if let CollectionAuthoringDefinition::Live {
                        policy, ..
                    } = &mut snapshot.state.definition
                    {
                        *policy =
                            LiveCollectionPolicyState::ReconfigurationRequired;
                    }
                }
                3 => {
                    snapshot.state.definition =
                        CollectionAuthoringDefinition::BrowseQuery {
                            query: CollectionBrowseQuery {
                                filters: MediaFilters::default(),
                                search: None,
                                expression: None,
                                sort: SortCriteria::default(),
                            },
                            query_hash: "query".into(),
                        }
                }
                4 => snapshot.state.collection_id = Uuid::from_u128(8).into(),
                _ => unreachable!(),
            }
            if matches!(case, 0 | 3) {
                snapshot.observation.live_version = None;
            }
            let mut replies = qualification_replies(live_caps(true, false));
            replies.push(snapshot_reply(&snapshot));
            let (url, server) = fixture_replies(replies);
            let client = client(url).await;
            let session = client
                .collection_authoring_session(ACCOUNT, SERVER)
                .await
                .unwrap();
            let result = session.qualified_snapshot(COLLECTION.into()).await;
            if case == 4 {
                assert_eq!(
                    result.unwrap_err().failure,
                    HistoryFailure::Protocol
                );
            } else {
                let qualified = result.unwrap();
                let mut request = live_request(&live_snapshot());
                request.expected_observation =
                    qualified.snapshot().observation.clone();
                if matches!(case, 0 | 3) {
                    request.expected = CollectionEditVersion::Manual {
                        definition_revision: 4,
                    };
                }
                assert!(
                    session
                        .prepare_edits_with_snapshot(&qualified, request)
                        .is_err()
                );
            }
            assert_eq!(server.join().unwrap().len(), 3);
        }
    }
    #[tokio::test]
    async fn intent_validates_original_references_aliases_versions_and_limits()
    {
        let mut replies = qualification_replies(live_caps(true, false));
        replies.push(snapshot_reply(&live_snapshot()));
        let (url, server) = fixture_replies(replies);
        let client = client(url).await;
        let session = client
            .collection_authoring_session(ACCOUNT, SERVER)
            .await
            .unwrap();
        let qualified =
            session.qualified_snapshot(COLLECTION.into()).await.unwrap();
        let valid = live_request(qualified.snapshot());
        assert!(
            session
                .prepare_edits_with_snapshot(&qualified, valid.clone())
                .is_ok()
        );
        // Multiple Pin aliases may resolve to the same known identity; rank it once.
        let mut aliases = valid.clone();
        aliases.edits.push(CollectionEdit::Add {
            client_key: "again".into(),
            media_id: MediaID::Movie(Uuid::from_u128(10).into()),
            title_override: None,
        });
        assert!(
            session
                .prepare_edits_with_snapshot(&qualified, aliases.clone())
                .is_ok()
        );
        keys_mut(&mut aliases).push(added("again"));
        assert!(
            session
                .prepare_edits_with_snapshot(&qualified, aliases)
                .is_err()
        );
        for case in 0..19 {
            let mut request = valid.clone();
            match case {
                0 => keys_mut(&mut request)[0] = existing("absent"),
                1 => keys_mut(&mut request)[1] = added("absent"),
                2 => {
                    keys_mut(&mut request).pop();
                }
                3 => keys_mut(&mut request).push(existing("opaque")),
                4 => request.order = Some(vec![]),
                5 => request.edits.push(request.edits[2].clone()),
                6 => {
                    request.edits[0] = CollectionEdit::Remove {
                        item_key: "absent".to_owned().into(),
                    }
                }
                7 => {
                    if let CollectionEdit::Add { media_id, .. } =
                        &mut request.edits[2]
                    {
                        *media_id = MediaID::Series(Uuid::from_u128(10).into());
                    }
                }
                8 => {
                    if let CollectionEdit::Add { client_key, .. } =
                        &mut request.edits[2]
                    {
                        *client_key = " ".into();
                    }
                }
                9 => {
                    if let CollectionEdit::Add { title_override, .. } =
                        &mut request.edits[2]
                    {
                        *title_override = Some("Alias".into());
                    }
                }
                10 => {
                    request.expected_observation.ordered_membership_hash =
                        "later".into()
                }
                11 => {
                    if let CollectionEditVersion::Live { version, .. } =
                        &mut request.expected
                    {
                        version.overlay += 1;
                    }
                }
                12 => {
                    request.edits = vec![
                        request.edits[0].clone();
                        COLLECTION_EDIT_LIMIT + 1
                    ]
                }
                13 => {
                    *keys_mut(&mut request) =
                        vec![existing("known"); BROWSE_MEMBER_LIMIT + 1]
                }
                14 => request.title = Some("x".repeat(513)),
                15 => request.operation_id = Uuid::nil(),
                16 => request.schema_version = 2,
                17 => {
                    if let CollectionEdit::Add { media_id, .. } =
                        &mut request.edits[2]
                    {
                        *media_id = MediaID::Movie(Uuid::nil().into());
                    }
                }
                18 => {
                    if let CollectionEdit::Add { client_key, .. } =
                        &mut request.edits[2]
                    {
                        *client_key = "x".repeat(129);
                    }
                }
                _ => unreachable!(),
            }
            let error = session
                .prepare_edits_with_snapshot(&qualified, request)
                .unwrap_err();
            assert_eq!(error.delivery, Delivery::NotDispatched, "case {case}");
        }
        assert_eq!(server.join().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn omitted_intent_retains_historical_bytes_and_canonical_receipt_hash()
     {
        const OLD: &[u8] = br#"{"schema_version":1,"operation_id":"00000000-0000-0000-0000-000000000003","expected":{"kind":"manual","definition_revision":4},"expected_observation":{"definition_revision":4,"authority":{"server_id":"00000000-0000-0000-0000-000000000002","policy_revision":1,"corpus_revision":2},"live_version":null,"ordered_membership_hash":"ordered","member_count":2},"title":null,"duplicate_policy":null,"edits":[],"order":null}"#;
        let (url, server) =
            fixture_replies(qualification_replies(live_caps(false, false)));
        let client = client(url).await;
        let session = client
            .collection_authoring_session(ACCOUNT, SERVER)
            .await
            .unwrap();
        let request: SaveCollectionEditsRequest =
            serde_json::from_slice(OLD).unwrap();
        assert!(request.live_order_intent.is_none());
        let prepared =
            session.prepare_edits(COLLECTION.into(), request).unwrap();
        assert_eq!(prepared.body, OLD);
        let stored = prepared.stored_intent().unwrap();
        assert_eq!(
            stored.expected_payload_hash().unwrap().as_deref(),
            Some(
                "v1:29b5de9971b7b2d9f66bdd5f9ea2b6a89fd47e0076d92542eb9b6c43c684d765"
            )
        );
        assert_eq!(session.prepare_original_retry(&stored).unwrap().body, OLD);
        assert_eq!(server.join().unwrap().len(), 2);
    }
    #[tokio::test]
    async fn lost_intent_response_recovers_exact_bytes_after_capability_change_and_checks_receipt_scope()
     {
        use ferrex_core::application::lab_selection::canonical_hash;
        let snapshot = live_snapshot();
        let request = live_request(&snapshot);
        let receipt = json!({"schema_version":1,"operation_id":request.operation_id,
            "payload_hash":canonical_hash(&("collection_edits_v1",CollectionId::from(COLLECTION),&request)).unwrap(),
            "collection_id":COLLECTION,"base_revision":4,"result_revision":5,
            "definition_hash":"definition","membership_hash":"members","member_count":2,
            "outcomes":[],"live_version":{"policy":1,"membership":2,"overlay":4},"available":true,"replayed":true});
        let mut wrong_collection = receipt.clone();
        wrong_collection["collection_id"] = json!(Uuid::from_u128(8));
        let mut replies = qualification_replies(live_caps(true, false));
        replies.push(snapshot_reply(&snapshot));
        replies.push(None); // server accepted the bytes, response lost; no automatic replay
        replies.extend(qualification_replies(live_caps(false, false)));
        replies.push(Some((404, json!({"error":"receipt not found"}))));
        replies.push(Some((200, json!({"status":"success","data":receipt}))));
        replies.push(Some((
            200,
            json!({"status":"success","data":wrong_collection}),
        )));
        let (url, server) = fixture_replies(replies);
        let client = client(url).await;
        let first = client
            .collection_authoring_session(ACCOUNT, SERVER)
            .await
            .unwrap();
        let qualified =
            first.qualified_snapshot(COLLECTION.into()).await.unwrap();
        let prepared = first
            .prepare_edits_with_snapshot(&qualified, request.clone())
            .unwrap();
        let stored = prepared.stored_intent().unwrap();
        let error = prepared.send().await.unwrap_err();
        assert_eq!(error.delivery, Delivery::Uncertain);
        let fresh = client
            .collection_authoring_session(ACCOUNT, SERVER)
            .await
            .unwrap();
        assert_eq!(
            fresh
                .prepare_edits_with_snapshot(&qualified, request)
                .unwrap_err()
                .failure,
            HistoryFailure::Unsupported
        );
        // Journal corruption or another account/origin/server cannot request a receipt.
        for field in ["account_id", "server_id", "origin"] {
            let mut json = serde_json::to_value(&stored).unwrap();
            json[field] = if field == "origin" {
                json!("http://127.0.0.1:1")
            } else {
                json!(Uuid::from_u128(99))
            };
            let foreign: StoredAuthoringWrite =
                serde_json::from_value(json).unwrap();
            assert!(fresh.receipt_for(&foreign).await.is_err());
            assert!(fresh.prepare_original_retry(&foreign).is_err());
        }
        let absent = fresh.receipt_for(&stored).await.unwrap_err();
        assert_eq!(absent.status, Some(404));
        let retry = fresh.prepare_original_retry(&stored).unwrap();
        assert_eq!(retry.operation_id(), stored.operation_id());
        assert_eq!(retry.body, stored.request_bytes());
        assert_eq!(retry.stored_intent().unwrap(), stored);
        retry.send().await.unwrap();
        let error = fresh.receipt_for(&stored).await.unwrap_err();
        assert_eq!(
            (error.failure, error.delivery),
            (HistoryFailure::Protocol, Delivery::ReadOnly)
        );
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 9);
        assert!(requests[3].starts_with(&format!(
            "POST /api/v1/collections/{COLLECTION}/edits "
        )));
        assert!(requests[6].starts_with(&format!(
            "GET /api/v1/collections/authoring-operations/{} ",
            stored.operation_id()
        )));
        assert_eq!(
            requests[3].split_once("\r\n\r\n").unwrap().1.as_bytes(),
            stored.request_bytes()
        );
        assert_eq!(
            requests[7].split_once("\r\n\r\n").unwrap().1.as_bytes(),
            stored.request_bytes()
        );
    }

    #[tokio::test]
    async fn ordered_pages_and_lost_append_retry_keep_occurrences() {
        use ferrex_core::api::types::collections::*;
        use ferrex_model::{
            LibraryId,
            catalog::{ItemId, ItemRef},
        };
        let id = CollectionId::new();
        let target = CollectionTarget::Catalog {
            target: ItemRef {
                library: LibraryId::new(),
                item: ItemId::generate(),
            },
        };
        let a = Uuid::now_v7();
        let b = Uuid::now_v7();
        let request = EditOrderedCollection {
            operation_id: Uuid::now_v7(),
            expected_revision: 1,
            observation: "one".into(),
            keep_all: true,
            edits: vec![OrderedCollectionEdit::Append {
                targets: vec![target],
            }],
        };
        let page = |key, next: Option<usize>, revision: u64| {
            let page = OrderedCollectionPage {
                shared_source: false,
                library_playlist: None,
                record_listens: true,
                access: None,
                collection_id: id,
                revision,
                editable: true,
                title: "Mix".into(),
                requires_ordered: true,
                duplicate_policy: CollectionDuplicatePolicy::KeepAll,
                entries: vec![OrderedCollectionEntry {
                    music: None,
                    id: key,
                    target: Some(target),
                    catalog_kind: Some("music.recording".into()),
                    title: "One".into(),
                    available: true,
                }],
                next,
                total: 2,
                observation: "two".into(),
            };
            Some((200, json!({"status":"success","data":page})))
        };
        let ack = OrderedCollectionReceipt {
            operation_id: request.operation_id,
            collection_id: id,
            revision: 2,
            added: vec![b],
            replayed: true,
        };
        let mut replies = qualification_replies(json!({
            "schema_version":1,"browse_query_v1":true,"atomic_edit_v1":true,
            "live_order_v1":false,"supported_media_types":[],"supported_sorts":[],
            "supported_search_modes":[],"max_query_members":100,"max_batch_edits":10
        }));
        replies.extend([
            None,
            Some((200, json!({"status":"success","data":ack}))),
            page(a, Some(1), 2),
            page(b, None, 2),
            page(a, Some(1), 2),
            page(b, None, 3),
        ]);
        let (url, server) = fixture_replies(replies);
        let client = client(url).await;
        let session = client
            .collection_authoring_session(ACCOUNT, SERVER)
            .await
            .unwrap();
        let lost = session.edit_ordered(id, &request).await.unwrap_err();
        assert_eq!(lost.delivery, Delivery::Uncertain);
        assert_eq!(session.edit_ordered(id, &request).await.unwrap(), ack);
        let saved = session.ordered(id).await.unwrap();
        assert_eq!(saved.entries[0].id, a);
        assert_eq!(saved.entries[1].id, b);
        assert_eq!(
            session.ordered(id).await.unwrap_err().failure,
            HistoryFailure::Conflict
        );
        let requests = server.join().unwrap();
        assert_eq!(
            requests[2].split_once("\r\n\r\n").unwrap().1,
            requests[3].split_once("\r\n\r\n").unwrap().1
        );
        assert!(requests[5].starts_with(&format!(
            "GET /api/v1/collections/{id}/ordered?offset=1 "
        )));
    }
}
