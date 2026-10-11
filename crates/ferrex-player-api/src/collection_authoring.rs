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
            path: v1::collections::BROWSE_UPDATE
                .replace("{collection_id}", &id.to_string()),
            method: Method::PUT,
            operation_id: request.operation_id,
            collection_id: Some(id),
            base_revision: Some(request.expected_revision),
            body: encode(&request)?,
        })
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
    pub fn operation_id(&self) -> Uuid {
        self.operation_id
    }
    pub async fn send(
        self,
    ) -> Result<CollectionAuthoringReceipt, AuthoringError> {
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
        validate_receipt(&result, self.operation_id, Delivery::Uncertain)?;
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
