//! Exact original Home commands. Pending-value persistence remains caller-owned.
mod source;
use super::*;
use crate::{
    api_client::NativeLineage,
    channels::{PersonalChannelCode, PersonalChannelError, PersonalDelivery},
};
use serde::{Deserialize, Serialize};
pub use source::{HomeSourceAction, HomeSourceFuture};
use std::{future::Future, pin::Pin};
use uuid::Uuid;

pub type HomeLayoutWriteResult<T> = crate::channels::PersonalResult<T>;
const MAX_REQUEST_BYTES: usize = 32 * 1024;

#[derive(Clone)]
pub(super) struct HomeReadProof {
    origin: String,
    lineage: NativeLineage,
    complete_v2: bool,
    layout_revision: i64,
    catalog_revision: String,
    keys: HashSet<String>,
    preferences: Vec<HomePreference>,
    management: Option<HomeChannelsConfigStateV1>,
    suggestions: bool,
}
impl std::fmt::Debug for HomeReadProof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HomeReadProof")
    }
}
impl HomeReadProof {
    pub(super) fn new(
        client: &ApiClient,
        lineage: &NativeLineage,
        request: &HomeLayoutReadRequest,
        wire: &HomeResponse,
    ) -> HomeLayoutWriteResult<Self> {
        Ok(Self {
            origin: origin(client)?,
            lineage: lineage.clone(),
            complete_v2: request.include_hidden
                && request.sources_v2.is_some()
                && wire.schema_version == 2
                && supports_sources_v2(wire),
            layout_revision: wire.layout_revision,
            catalog_revision: wire.catalog_revision.clone(),
            keys: wire.rows.iter().map(|r| r.row_key.clone()).collect(),
            preferences: wire
                .rows
                .iter()
                .map(|row| HomePreference {
                    row_key: row.row_key.clone(),
                    hidden: row.hidden,
                    pinned: row.pinned,
                    position: row.position,
                })
                .collect(),
            management: supported_channels_config(wire).cloned(),
            suggestions: wire
                .suggestions
                .as_ref()
                .and_then(|s| s.v1())
                .is_some(),
        })
    }
}

/// Credential-free original intent, not authority. Deserialize then explicitly restore.
/// The fixed PUT route can never be supplied by this stored value.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredHomeLayoutV2 {
    version: u32,
    origin: String,
    server_id: Uuid,
    account_id: Uuid,
    body: String,
}
impl std::fmt::Debug for StoredHomeLayoutV2 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredHomeLayoutV2")
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

/// Immutable serialized bytes and original CAS, captured before queuing submission.
/// Clone/retain this value for explicit original retries; never mint another ID.
#[derive(Clone)]
pub struct PreparedHomeLayoutV2 {
    original: StoredHomeLayoutV2,
    mutation_id: Uuid,
    expected_revision: i64,
    lineage: NativeLineage,
    authority: crate::content_access::ContentAccessReceipt,
}
impl std::fmt::Debug for PreparedHomeLayoutV2 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedHomeLayoutV2")
            .field("mutation_id", &self.mutation_id)
            .finish_non_exhaustive()
    }
}
impl PreparedHomeLayoutV2 {
    pub fn mutation_id(&self) -> Uuid {
        self.mutation_id
    }
    /// Export remains possible after logout/retirement, without any credential.
    pub fn stored_intent(&self) -> StoredHomeLayoutV2 {
        self.original.clone()
    }
}

/// An original receipt plus current layout. Replay need not match the old selection.
#[derive(Debug, Clone)]
pub struct HomeLayoutWriteResponse {
    pub wire: HomeLayoutResponse,
    authority: crate::content_access::ContentAccessReceipt,
    session_fence: CardSessionFence,
}
impl HomeLayoutWriteResponse {
    /// Check before installing current response data, including a replay's newer layout.
    pub fn is_current(
        &self,
        active: &crate::content_access::ContentAccessReceipt,
    ) -> bool {
        self.session_fence.is_current()
            && self.authority.is_current(crate::content_access::now())
            && active.is_current(crate::content_access::now())
            && same_scope(&self.authority, active)
    }
}
fn local() -> PersonalChannelError {
    PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
}
fn authentication(delivery: PersonalDelivery) -> PersonalChannelError {
    PersonalChannelError {
        code: PersonalChannelCode::Authentication,
        delivery,
        status: None,

        message: None,
    }
}
fn origin(client: &ApiClient) -> HomeLayoutWriteResult<String> {
    ApiClient::normalize_scope(client.scope_key()).map_err(|_| local())
}
fn valid_rows(rows: &[HomePreference]) -> bool {
    let mut keys = HashSet::new();
    let mut positions = HashSet::new();
    rows.len() <= MAX_SOURCE_HOME_ROWS
        && rows.iter().all(|row| {
            !row.row_key.is_empty()
                && row.row_key.len() <= 80
                && keys.insert(&row.row_key)
                && positions.insert(row.position)
                && (row.position as usize) < rows.len()
        })
}
fn valid_request(request: &HomeLayoutRequestV2) -> bool {
    request.schema_version == 2
        && !request.mutation_id.is_nil()
        && request.expected_revision >= 0
        && request.expected_revision < i64::MAX
        && !request.expected_catalog_revision.is_empty()
        && request.expected_catalog_revision.len() <= 128
        && valid_rows(&request.rows)
        && match &request.channels {
            HomeChannelsChangeV1::Set { channel_ids } => {
                let mut ids = HashSet::new();
                request.rows.iter().any(|r| r.row_key == CHANNELS_ROW)
                    && channel_ids
                        .iter()
                        .all(|id| !id.is_nil() && ids.insert(id))
            }
            HomeChannelsChangeV1::Remove => {
                !request.rows.iter().any(|r| r.row_key == CHANNELS_ROW)
            }
            HomeChannelsChangeV1::Keep => true,
        }
}
impl ApiClient {
    fn home_write_binding(
        &self,
        current: &HomeLayoutReadResponse,
    ) -> HomeLayoutWriteResult<()> {
        if !current.is_current(&current.authority)
            || current.write_proof.origin != origin(self)?
            || self
                .check_native_lineage(
                    &current.write_proof.lineage,
                    Delivery::NotDispatched,
                )
                .is_err()
        {
            return Err(authentication(PersonalDelivery::NotDispatched));
        }
        Ok(())
    }
    /// Fresh Set requires complete supported management; Keep may preserve opaque state.
    pub fn prepare_home_layout_v2(
        &self,
        current: &HomeLayoutReadResponse,
        request: HomeLayoutRequestV2,
    ) -> HomeLayoutWriteResult<PreparedHomeLayoutV2> {
        self.home_write_binding(current)?;
        let proof = &current.write_proof;
        if !proof.complete_v2
            || !valid_request(&request)
            || request.expected_revision != proof.layout_revision
            || request.expected_catalog_revision != proof.catalog_revision
            || (request.suggestion_action.is_some() && !proof.suggestions)
        {
            return Err(local());
        }
        let mut keys = proof.keys.clone();
        match &request.channels {
            HomeChannelsChangeV1::Keep => {}
            HomeChannelsChangeV1::Set { channel_ids } => {
                let Some(management) = &proof.management else {
                    return Err(local());
                };
                if matches!(
                    management,
                    HomeChannelsConfigStateV1::NotConfigured
                ) && channel_ids.is_empty()
                {
                    return Err(local());
                }
                keys.insert(CHANNELS_ROW.into());
            }
            HomeChannelsChangeV1::Remove => {
                if !keys.remove(CHANNELS_ROW) {
                    return Err(local());
                }
            }
        }
        if request
            .rows
            .iter()
            .map(|r| r.row_key.clone())
            .collect::<HashSet<_>>()
            != keys
        {
            return Err(local());
        }
        let body = serde_json::to_string(&request).map_err(|_| local())?;
        if body.len() > MAX_REQUEST_BYTES {
            return Err(local());
        }
        Ok(PreparedHomeLayoutV2 {
            original: StoredHomeLayoutV2 {
                version: 1,
                origin: proof.origin.clone(),
                server_id: current.authority.server_id,
                account_id: current.authority.account_id,
                body,
            },
            mutation_id: request.mutation_id,
            expected_revision: request.expected_revision,
            lineage: proof.lineage.clone(),
            authority: current.authority.clone(),
        })
    }
    /// Explicit original recovery rebinds exact bytes after same-account restoration.
    /// It does not require fresh Set metadata or repair the old CAS.
    pub fn restore_home_layout_v2(
        &self,
        current_identity: &HomeLayoutReadResponse,
        original: &StoredHomeLayoutV2,
    ) -> HomeLayoutWriteResult<PreparedHomeLayoutV2> {
        self.home_write_binding(current_identity)?;
        if original.version != 1
            || original.origin != current_identity.write_proof.origin
            || original.server_id != current_identity.authority.server_id
            || original.account_id != current_identity.authority.account_id
            || original.body.len() > MAX_REQUEST_BYTES
        {
            return Err(local());
        }
        let request: HomeLayoutRequestV2 =
            serde_json::from_str(&original.body).map_err(|_| local())?;
        if !valid_request(&request)
            || serde_json::to_string(&request).map_err(|_| local())?
                != original.body
        {
            return Err(local());
        }
        Ok(PreparedHomeLayoutV2 {
            original: original.clone(),
            mutation_id: request.mutation_id,
            expected_revision: request.expected_revision,
            lineage: current_identity.write_proof.lineage.clone(),
            authority: current_identity.authority.clone(),
        })
    }
    /// One exact PUT; no refresh/retry/downgrade. Later rejection cannot settle an
    /// earlier uncertain save: the caller retains uncertainty until its receipt.
    pub fn submit_home_layout_v2(
        &self,
        prepared: PreparedHomeLayoutV2,
    ) -> Pin<
        Box<
            dyn Future<Output = HomeLayoutWriteResult<HomeLayoutWriteResponse>>
                + Send
                + 'static,
        >,
    > {
        let client = self.clone();
        // Capture this receiver synchronously; a foreign handle never adopts it.
        let binding = self
            .check_native_lineage(&prepared.lineage, Delivery::NotDispatched)
            .map_err(|_| authentication(PersonalDelivery::NotDispatched));
        Box::pin(async move {
            binding?;
            client
                .check_native_lineage(
                    &prepared.lineage,
                    Delivery::NotDispatched,
                )
                .map_err(|_| authentication(PersonalDelivery::NotDispatched))?;
            if !prepared.authority.is_current(crate::content_access::now())
                || origin(&client)? != prepared.original.origin
                || client.get_token().await.and_then(|t| t.user_id)
                    != Some(prepared.original.account_id)
            {
                return Err(authentication(PersonalDelivery::NotDispatched));
            }
            let wire: HomeLayoutResponse = tokio::time::timeout(
                Duration::from_secs(HOME_LAYOUT_DEADLINE_SECONDS),
                client.personal_request_bounded(
                    &prepared.lineage,
                    reqwest::Method::PUT,
                    ferrex_core::api::routes::v1::home::LAYOUT,
                    &[],
                    Some(prepared.original.body.as_bytes()),
                    true,
                    HOME_LAYOUT_MAX_RESPONSE_BYTES,
                ),
            )
            .await
            .map_err(|_| {
                PersonalChannelError::protocol(PersonalDelivery::Uncertain)
            })??;
            if wire.schema_version != 2
                || wire.receipt.mutation_id != prepared.mutation_id
                || wire.receipt.revision != prepared.expected_revision + 1
                || wire.layout_revision < wire.receipt.revision
                || (!wire.replayed
                    && wire.layout_revision != wire.receipt.revision)
                || wire.catalog_revision.is_empty()
                || wire.catalog_revision.len() > 128
                || wire.receipt.catalog_revision.is_empty()
                || wire.receipt.catalog_revision.len() > 128
                || (!wire.replayed
                    && wire.catalog_revision != wire.receipt.catalog_revision)
                || !valid_rows(&wire.rows)
            {
                return Err(PersonalChannelError::protocol(
                    PersonalDelivery::Uncertain,
                ));
            }
            client
                .check_native_lineage(&prepared.lineage, Delivery::Uncertain)
                .map_err(|_| authentication(PersonalDelivery::Uncertain))?;
            Ok(HomeLayoutWriteResponse {
                wire,
                authority: prepared.authority,
                session_fence: CardSessionFence::new(client, prepared.lineage),
            })
        })
    }
}
