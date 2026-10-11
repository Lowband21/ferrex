//! Login-scoped collection authoring. No automatic submission or receipt replay.
use crate::history::{Delivery, HistoryError, HistoryFailure};
use crate::{ApiClient, api_client::NativeLineage};
pub use ferrex_core::api::types::collection_authoring::*;
use ferrex_core::api::types::collections::CollectionId;
use ferrex_core::{
    api::routes::v1, domain::content_access::ContentAccessSnapshot,
};
use reqwest::Method;
use uuid::Uuid;

pub type AuthoringError = HistoryError;

#[derive(Clone)]
pub struct CollectionAuthoringSession {
    client: ApiClient,
    lineage: NativeLineage,
    account_id: Uuid,
    authority: CollectionAuthoringAuthority,
    capabilities: CollectionAuthoringCapabilities,
}
impl std::fmt::Debug for CollectionAuthoringSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CollectionAuthoringSession")
            .finish_non_exhaustive()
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
            let identity: ContentAccessSnapshot = client
                .native_request(
                    &lineage,
                    Method::GET,
                    "/api/v1/users/me/content-access",
                    &[],
                    None,
                    false,
                )
                .await?;
            if identity.account_id != account_id
                || identity.server_id != server_id
                || !identity.is_current_at(chrono::Utc::now())
            {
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

    pub fn prepare_edits(
        &self,
        id: CollectionId,
        request: SaveCollectionEditsRequest,
    ) -> Result<PreparedBrowseWrite, AuthoringError> {
        self.client
            .check_native_lineage(&self.lineage, Delivery::NotDispatched)?;
        let base = match &request.expected {
            CollectionEditVersion::Manual {
                definition_revision,
            } => *definition_revision,
            CollectionEditVersion::Live {
                definition_revision,
                version,
            } => {
                if !self.capabilities.live_order_v1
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
        let url = reqwest::Url::parse(self.client.base_url())
            .map_err(|_| HistoryError::local(HistoryFailure::InvalidRequest))?;
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(HistoryError::local(HistoryFailure::InvalidRequest));
        }
        Ok(url.as_str().trim_end_matches('/').to_owned())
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
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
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
        let capabilities = json!({"schema_version":1,"browse_query_v1":enabled,"atomic_edit_v1":false,"live_order_v1":false,"supported_media_types":[],"supported_sorts":[],"supported_search_modes":[],"max_query_members":100,"max_batch_edits":0});
        let mut replies = vec![
            Some((200, json!({"status":"success","data":identity}))),
            Some((200, json!({"status":"success","data":capabilities}))),
        ];
        if let Some(last) = last {
            replies.push(last);
        }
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
}
