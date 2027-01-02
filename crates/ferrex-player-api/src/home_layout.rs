//! Captured personalized Home reads and exact prepared source-aware layout writes.
mod write;
use crate::{ApiClient, history::Delivery, media_cards::CardSessionFence};
pub use ferrex_core::api::types::home::HomeResponse;
use ferrex_core::{
    api::types::{
        discovery::DiscoveryMediaType, home::*,
        native_capabilities::NativeCapabilities,
    },
    domain::{
        content_access::ContentAccessSnapshot,
        home::{CHANNELS_ROW, MAX_HOME_ROWS, MAX_SOURCE_HOME_ROWS},
    },
};
use ferrex_player_foundation::repository::{RepositoryError, RepositoryResult};
use std::{collections::HashSet, time::Duration};
pub use write::{
    HomeLayoutWriteResponse, HomeLayoutWriteResult, HomeSourceAction,
    HomeSourceFuture, PreparedHomeLayoutV2, StoredHomeLayoutV2,
};

pub const HOME_LAYOUT_DEFAULT_LIMIT: u16 = 20;
pub const HOME_LAYOUT_MAX_LIMIT: u16 = 40;
pub const HOME_LAYOUT_MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
pub const HOME_LAYOUT_DEADLINE_SECONDS: u64 = 10;

/// `limit` is the number of items per row, not a row count or pagination offset.
#[derive(Debug, Clone)]
pub struct HomeLayoutReadRequest {
    pub authority: crate::content_access::ContentAccessReceipt,
    pub include_hidden: bool,
    pub limit: u16,
    sources_v2: Option<HomeSourcesProof>,
    negotiate_sources: bool,
}
#[derive(Debug, Clone)]
struct HomeSourcesProof {
    authority: crate::content_access::ContentAccessReceipt,
    session_fence: CardSessionFence,
    channel_resume: bool,
}
impl HomeLayoutReadRequest {
    /// Include hidden preferences for faithful layout readback, with 20 items per row.
    pub fn new(authority: crate::content_access::ContentAccessReceipt) -> Self {
        Self {
            authority,
            include_hidden: true,
            limit: HOME_LAYOUT_DEFAULT_LIMIT,
            sources_v2: None,
            negotiate_sources: false,
        }
    }
    /// Negotiate with the cheap capability read under the same captured login.
    pub fn negotiate_sources(mut self) -> Self {
        self.negotiate_sources = true;
        self
    }
    /// Opt in using a still-current captured Home read with the exact known capability.
    /// The existing ApiService method carries this request; no extra endpoint or client.
    pub fn with_sources_v2(
        mut self,
        advertised: &HomeLayoutReadResponse,
    ) -> RepositoryResult<Self> {
        self.validate()?;
        if !advertised.is_current(&self.authority)
            || !supports_sources_v2(&advertised.wire)
        {
            return Err(RepositoryError::QueryFailed("Personalized Home sources v2 are unsupported or no longer current".into()));
        }
        self.sources_v2 = Some(HomeSourcesProof {
            authority: advertised.authority.clone(),
            session_fence: advertised.session_fence.clone(),
            channel_resume: advertised.channel_resume,
        });
        Ok(self)
    }
    pub fn validate(&self) -> RepositoryResult<()> {
        if !(1..=HOME_LAYOUT_MAX_LIMIT).contains(&self.limit)
            || self.authority.account_id.is_nil()
            || self.authority.server_id.is_nil()
            || !self.authority.is_current(crate::content_access::now())
            || self.sources_v2.as_ref().is_some_and(|proof| {
                !proof.session_fence.is_current()
                    || !proof.authority.is_current(crate::content_access::now())
                    || !same_scope(&proof.authority, &self.authority)
            })
        {
            return Err(invalid());
        }
        Ok(())
    }
    fn validate_wire(&self, wire: &HomeResponse) -> RepositoryResult<()> {
        self.validate()?;
        let source_aware = self.sources_v2.is_some();
        let row_limit = if source_aware {
            MAX_SOURCE_HOME_ROWS
        } else {
            MAX_HOME_ROWS
        };
        if wire.schema_version != if source_aware { 2 } else { 1 }
            || wire.server_id != self.authority.server_id
            || wire.authority.policy_revision != self.authority.policy_revision
            || wire.authority.corpus_revision != self.authority.corpus_revision
            || wire.layout_revision < 0
            || wire.catalog_revision.is_empty()
            || wire.catalog_revision.len() > 128
            || wire.continue_channel_ids.len() > 10
            || !wire.valid_channel_slots(usize::from(self.limit))
            || (!self
                .sources_v2
                .as_ref()
                .is_some_and(|proof| proof.channel_resume)
                && (!wire.continue_channel_ids.is_empty()
                    || !wire.channel_slots.is_empty()))
            || wire.continue_channel_ids.iter().any(uuid::Uuid::is_nil)
            || wire
                .continue_channel_ids
                .iter()
                .collect::<HashSet<_>>()
                .len()
                != wire.continue_channel_ids.len()
            || wire.rows.len() > row_limit
            || (source_aware && !supports_sources_v2(wire))
            || (wire.rows.len() > MAX_HOME_ROWS
                && !wire
                    .rows
                    .iter()
                    .any(|row| row.kind == HomeRowKind::Channels))
        {
            return Err(invalid());
        }
        let mut keys = HashSet::new();
        let mut positions = HashSet::new();
        for row in &wire.rows {
            if row.row_key.is_empty()
                || row.row_key.len() > 80
                || !keys.insert(&row.row_key)
                || row.position as usize >= row_limit
                || !positions.insert(row.position)
                || row.title.len() > 512
                || row.items.len() > usize::from(self.limit)
                || !row.valid_catalog(usize::from(self.limit))
                || row.catalog_entries().iter().any(|entry| {
                    !source_aware
                        || !self
                            .authority
                            .permitted_library_ids
                            .contains(&entry.summary.target.library)
                })
                || (!self.include_hidden && row.hidden)
                || row.collection_id.is_some_and(|id| id.0.is_nil())
            {
                return Err(invalid());
            }
            if row.kind == HomeRowKind::Channels
                || matches!(row.source, Some(HomeRowSource::Channels { .. }))
            {
                let Some(HomeRowSource::Channels {
                    version: 1,
                    channel_ids,
                }) = &row.source
                else {
                    return Err(invalid());
                };
                let mut ids = HashSet::new();
                if !source_aware
                    || row.kind != HomeRowKind::Channels
                    || row.row_key != CHANNELS_ROW
                    || row.collection_id.is_some()
                    || row.can_copy
                    || !row.items.is_empty()
                    || row.definition_revision.is_some()
                    || channel_ids
                        .iter()
                        .any(|id| id.is_nil() || !ids.insert(*id))
                    || match row.state {
                        HomeRowState::Ready => {
                            row.hidden || channel_ids.is_empty()
                        }
                        HomeRowState::Empty | HomeRowState::Unavailable => {
                            row.hidden || !channel_ids.is_empty()
                        }
                        HomeRowState::Hidden => !row.hidden,
                    }
                {
                    return Err(invalid());
                }
                continue;
            }
            if row.row_key == CHANNELS_ROW
                || match row.state {
                    HomeRowState::Ready => {
                        row.hidden || row.displayed_len() == 0
                    }
                    HomeRowState::Empty => row.hidden || !row.items.is_empty(),
                    HomeRowState::Hidden => {
                        !row.hidden || !row.items.is_empty()
                    }
                    HomeRowState::Unavailable => !row.items.is_empty(),
                }
            {
                return Err(invalid());
            }
            // Identity/type must stay intact. Home items have no library owner;
            // detail/playback resolution must still use current authorized APIs.
            // KeepAll collections may repeat media; preserve each ordered occurrence.
            for item in &row.items {
                if item.media_id.as_uuid().is_nil()
                    || item.media_type != DiscoveryMediaType::from(&item.media_id)
                    || item.id != ferrex_core::api::types::discovery::discovery_media_stable_id(&item.media_id)
                {
                    return Err(invalid());
                }
            }
        }
        Ok(())
    }
}

/// Server order, hidden state, source provenance and revisions are preserved verbatim.
/// This bounded snapshot grants no mutation or playback authorization.
#[derive(Debug, Clone)]
pub struct HomeLayoutReadResponse {
    pub wire: HomeResponse,
    authority: crate::content_access::ContentAccessReceipt,
    session_fence: CardSessionFence,
    write_proof: write::HomeReadProof,
    channel_resume: bool,
}
impl HomeLayoutReadResponse {
    /// Complete saved selection for Set editing, never the authorized display subset.
    /// Absence, unsupported/invalid data or stale identity permits no editing proof.
    pub fn channels_config_for_editing(
        &self,
        current: &crate::content_access::ContentAccessReceipt,
    ) -> Option<&HomeChannelsConfigStateV1> {
        if self.wire.schema_version != 2 || !self.is_current(current) {
            return None;
        }
        supported_channels_config(&self.wire)
    }

    /// Recheck before installing or consuming a retained asynchronous response.
    pub fn is_current(
        &self,
        current: &crate::content_access::ContentAccessReceipt,
    ) -> bool {
        self.session_fence.is_current()
            && self.authority.is_current(crate::content_access::now())
            && current.is_current(crate::content_access::now())
            && self.authority.account_id == current.account_id
            && self.authority.server_id == current.server_id
            && self.authority.policy_revision == current.policy_revision
            && self.authority.corpus_revision == current.corpus_revision
            && self.authority.permitted_library_ids
                == current.permitted_library_ids
    }
}
fn supported_channels_config(
    wire: &HomeResponse,
) -> Option<&HomeChannelsConfigStateV1> {
    let management = wire.channels_config_v1.as_ref()?;
    if !management.is_supported() {
        return None;
    }
    for row in &wire.rows {
        if let Some(HomeRowSource::Channels { channel_ids, .. }) = &row.source {
            match management {
                HomeChannelsConfigStateV1::Configured { config }
                    if {
                        let mut saved = config.channel_ids.iter();
                        channel_ids
                            .iter()
                            .all(|id| saved.by_ref().any(|saved| saved == id))
                    } => {}
                _ => return None,
            }
        }
    }
    Some(management)
}

fn same_scope(a: &ContentAccessSnapshot, b: &ContentAccessSnapshot) -> bool {
    a.account_id == b.account_id
        && a.server_id == b.server_id
        && a.policy_revision == b.policy_revision
        && a.corpus_revision == b.corpus_revision
        && a.permitted_library_ids == b.permitted_library_ids
}
fn supports_sources_v2(wire: &HomeResponse) -> bool {
    wire.row_sources
        .as_ref()
        .is_some_and(HomeRowSourceSupport::supports_sources_v2)
}
fn invalid() -> RepositoryError {
    RepositoryError::QueryFailed(
        "Personalized Home response could not be verified".into(),
    )
}
fn read_error(error: crate::channels::PersonalChannelError) -> RepositoryError {
    error
        .status
        .map_or_else(invalid, |status| RepositoryError::HttpStatus {
            status,
            detail: "Personalized Home read was rejected".into(),
        })
}
impl ApiClient {
    /// Capture before polling. Use the verified login's optional first Home
    /// advertisement once. Otherwise the capabilities and Home GETs share one
    /// deadline. No refresh, retry, redirect or mutation.
    pub fn read_home_layout(
        &self,
        mut request: HomeLayoutReadRequest,
    ) -> impl std::future::Future<
        Output = RepositoryResult<HomeLayoutReadResponse>,
    > + Send
    + 'static {
        let lineage = self.capture_personal_lineage();
        let client = self.clone();
        async move {
            request.validate()?;
            let lineage = lineage.map_err(|_| invalid())?;
            client
                .check_native_lineage(&lineage, Delivery::NotDispatched)
                .map_err(|_| invalid())?;
            let token = client.get_token().await.ok_or_else(invalid)?;
            // The wire authority omits account_id, so bind it to the captured login.
            if token.user_id != Some(request.authority.account_id) {
                return Err(invalid());
            }
            let deadline = tokio::time::Instant::now()
                + Duration::from_secs(HOME_LAYOUT_DEADLINE_SECONDS);
            if request.negotiate_sources {
                let home = if let Some(home) =
                    client.take_first_home(&lineage, &request.authority)
                {
                    home
                } else {
                    let negotiate = client.personal_request_bounded(
                        &lineage,
                        reqwest::Method::GET,
                        ferrex_core::api::routes::v1::native::CAPABILITIES,
                        &[],
                        None,
                        false,
                        HOME_LAYOUT_MAX_RESPONSE_BYTES,
                    );
                    let capabilities: NativeCapabilities =
                        tokio::time::timeout_at(deadline, negotiate)
                            .await
                            .map_err(|_| invalid())?
                            .map_err(read_error)?;
                    if capabilities.schema_version != 1
                        || capabilities.server_id != request.authority.server_id
                    {
                        return Err(invalid());
                    }
                    capabilities
                        .home
                        .filter(|home| home.version == 1)
                        .ok_or_else(invalid)?
                };
                request.sources_v2 = home
                    .row_sources
                    .as_ref()
                    .is_some_and(HomeRowSourceSupport::supports_sources_v2)
                    .then(|| HomeSourcesProof {
                        authority: request.authority.clone(),
                        channel_resume: home.channel_resume_version == Some(1),
                        session_fence: CardSessionFence::new(
                            client.clone(),
                            lineage.clone(),
                        ),
                    });
                request.validate()?;
            }
            let mut query = vec![
                ("include_hidden", request.include_hidden.to_string()),
                ("limit", request.limit.to_string()),
            ];
            if request.sources_v2.is_some() {
                query.push(("sources_version", "2".into()));
                if request
                    .sources_v2
                    .as_ref()
                    .is_some_and(|proof| proof.channel_resume)
                {
                    query.push(("channel_resume_version", "1".into()));
                }
            }
            let wire: HomeResponse = tokio::time::timeout_at(
                deadline,
                client.personal_request_bounded(
                    &lineage,
                    reqwest::Method::GET,
                    ferrex_core::api::routes::v1::home::ROOT,
                    &query,
                    None,
                    false,
                    HOME_LAYOUT_MAX_RESPONSE_BYTES,
                ),
            )
            .await
            .map_err(|_| invalid())?
            .map_err(read_error)?;
            client
                .check_native_lineage(&lineage, Delivery::ReadOnly)
                .map_err(|_| invalid())?;
            request.validate_wire(&wire)?;
            let write_proof =
                write::HomeReadProof::new(&client, &lineage, &request, &wire)
                    .map_err(|_| invalid())?;
            Ok(HomeLayoutReadResponse {
                channel_resume: request
                    .sources_v2
                    .as_ref()
                    .is_some_and(|proof| proof.channel_resume),
                wire,
                write_proof,
                authority: request.authority,
                session_fence: CardSessionFence::new(client, lineage),
            })
        }
    }
}

#[cfg(test)]
#[path = "home_layout_tests.rs"]
mod tests;
