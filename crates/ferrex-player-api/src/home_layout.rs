//! Read-only personalized Home rows from the existing Home service.
//! Layout writes use core's `HomeLayoutResponse`; this module reads `HomeResponse`.
use crate::{ApiClient, history::Delivery, media_cards::CardSessionFence};
pub use ferrex_core::api::types::home::HomeResponse;
use ferrex_core::{
    api::types::{discovery::DiscoveryMediaType, home::*},
    domain::{content_access::ContentAccessSnapshot, home::MAX_HOME_ROWS},
};
use ferrex_player_foundation::repository::{RepositoryError, RepositoryResult};
use std::{collections::HashSet, time::Duration};

pub const HOME_LAYOUT_DEFAULT_LIMIT: u16 = 20;
pub const HOME_LAYOUT_MAX_LIMIT: u16 = 40;
pub const HOME_LAYOUT_MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
pub const HOME_LAYOUT_DEADLINE_SECONDS: u64 = 10;

/// `limit` is the number of items per row, not a row count or pagination offset.
#[derive(Debug, Clone)]
pub struct HomeLayoutReadRequest {
    pub authority: ContentAccessSnapshot,
    pub include_hidden: bool,
    pub limit: u16,
}
impl HomeLayoutReadRequest {
    /// Include hidden preferences for faithful layout readback, with 20 items per row.
    pub fn new(authority: ContentAccessSnapshot) -> Self {
        Self {
            authority,
            include_hidden: true,
            limit: HOME_LAYOUT_DEFAULT_LIMIT,
        }
    }
    pub fn validate(&self) -> RepositoryResult<()> {
        if !(1..=HOME_LAYOUT_MAX_LIMIT).contains(&self.limit)
            || self.authority.account_id.is_nil()
            || self.authority.server_id.is_nil()
            || !self.authority.is_current_at(chrono::Utc::now())
        {
            return Err(invalid());
        }
        Ok(())
    }
    fn validate_wire(&self, wire: &HomeResponse) -> RepositoryResult<()> {
        self.validate()?;
        if wire.schema_version != 1
            || wire.server_id != self.authority.server_id
            || wire.authority.policy_revision != self.authority.policy_revision
            || wire.authority.corpus_revision != self.authority.corpus_revision
            || wire.layout_revision < 0
            || wire.catalog_revision.is_empty()
            || wire.catalog_revision.len() > 128
            || wire.rows.len() > MAX_HOME_ROWS
        {
            return Err(invalid());
        }
        let mut keys = HashSet::new();
        let mut positions = HashSet::new();
        for row in &wire.rows {
            if row.row_key.is_empty()
                || row.row_key.len() > 80
                || !keys.insert(&row.row_key)
                || row.position as usize >= MAX_HOME_ROWS
                || !positions.insert(row.position)
                || row.title.len() > 512
                || row.items.len() > usize::from(self.limit)
                || (!self.include_hidden && row.hidden)
                || row.collection_id.is_some_and(|id| id.0.is_nil())
                || match row.state {
                    HomeRowState::Ready => row.hidden || row.items.is_empty(),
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
    authority: ContentAccessSnapshot,
    session_fence: CardSessionFence,
}
impl HomeLayoutReadResponse {
    /// Recheck before installing or consuming a retained asynchronous response.
    pub fn is_current(&self, current: &ContentAccessSnapshot) -> bool {
        self.session_fence.is_current()
            && self.authority.is_current_at(chrono::Utc::now())
            && current.is_current_at(chrono::Utc::now())
            && self.authority.account_id == current.account_id
            && self.authority.server_id == current.server_id
            && self.authority.policy_revision == current.policy_revision
            && self.authority.corpus_revision == current.corpus_revision
            && self.authority.permitted_library_ids
                == current.permitted_library_ids
    }
}
fn invalid() -> RepositoryError {
    RepositoryError::QueryFailed(
        "Personalized Home response could not be verified".into(),
    )
}
impl ApiClient {
    /// Capture before polling. One bounded GET; no refresh, retry, redirect or mutation.
    pub fn read_home_layout(
        &self,
        request: HomeLayoutReadRequest,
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
            let query = [
                ("include_hidden", request.include_hidden.to_string()),
                ("limit", request.limit.to_string()),
            ];
            let wire: HomeResponse = tokio::time::timeout(
                Duration::from_secs(HOME_LAYOUT_DEADLINE_SECONDS),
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
            .map_err(|e| {
                e.status.map_or_else(invalid, |status| {
                    RepositoryError::HttpStatus {
                        status,
                        detail: "Personalized Home read was rejected".into(),
                    }
                })
            })?;
            client
                .check_native_lineage(&lineage, Delivery::ReadOnly)
                .map_err(|_| invalid())?;
            request.validate_wire(&wire)?;
            Ok(HomeLayoutReadResponse {
                wire,
                authority: request.authority,
                session_fence: CardSessionFence::new(client, lineage),
            })
        }
    }
}

#[cfg(test)]
#[path = "home_layout_tests.rs"]
mod tests;
