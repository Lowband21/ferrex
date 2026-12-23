//! Captured-session, bounded Home reads; never a canonical media bootstrap.
use crate::{ApiClient, history::Delivery, media_cards::CardSessionFence};
use ferrex_core::{
    api::types::{
        catalog_indices::AllLibraryIndexStamp,
        collection_authoring::CollectionBrowseQuery,
        discovery::DiscoveryPlaybackHint, home_rows::*,
        media_cards::MEDIA_CARDS_SYNOPSIS_CHARACTERS,
    },
    query::types::{MediaFilters, MediaTypeFilter, SortCriteria},
};
use ferrex_model::MediaID;
use ferrex_player_foundation::repository::{RepositoryError, RepositoryResult};
use std::{collections::HashSet, time::Duration};

#[derive(Debug, Clone)]
pub struct HomeRowsRequest {
    pub authority: crate::content_access::ContentAccessReceipt,
    pub wire: ReadHomeRowsRequest,
}
#[derive(Debug, Clone)]
pub struct HomeRowsResponse {
    pub wire: ReadHomeRowsResponse,
    pub session_fence: Option<CardSessionFence>,
}
fn invalid() -> RepositoryError {
    RepositoryError::QueryFailed("Home rows could not be verified".into())
}
impl HomeRowsRequest {
    fn permits_stamp(&self, stamp: &AllLibraryIndexStamp) -> bool {
        stamp.account_id == self.authority.account_id
            && stamp.server_id == self.authority.server_id
            && stamp.policy_revision == self.authority.policy_revision
            && stamp.corpus_revision == self.authority.corpus_revision
            && stamp.catalog_sequence >= 0
            && stamp.watch_sequence >= 0
    }
    pub fn validate(&self) -> RepositoryResult<()> {
        let mut keys = HashSet::new();
        if self.wire.schema_version != HOME_ROWS_VERSION
            || self.wire.request_id.is_nil()
            || self.wire.windows.is_empty()
            || self.wire.windows.len() > HOME_ROWS_WINDOW_LIMIT
            || self
                .wire
                .windows
                .iter()
                .map(|w| usize::from(w.limit))
                .sum::<usize>()
                > HOME_ROWS_MEMBER_LIMIT
            || !self.authority.is_current(crate::content_access::now())
            || self
                .wire
                .expected
                .as_ref()
                .is_some_and(|s| !self.permits_stamp(s))
        {
            return Err(invalid());
        }
        for window in &self.wire.windows {
            let query = serde_json::to_vec(&normalized_query(
                window.row_key,
                window.query.as_ref(),
            )?)
            .map_err(|_| invalid())?;
            if !keys.insert((window.row_key, query)) {
                return Err(invalid());
            }
            match window.row_key {
                HomeRowKey::Library { library_id, .. } => {
                    if library_id.0.is_nil()
                        || !self
                            .authority
                            .permitted_library_ids
                            .contains(&library_id)
                    {
                        return Err(invalid());
                    }
                }
                _ if window.query.is_some() => return Err(invalid()),
                _ => {}
            }
        }
        Ok(())
    }
    pub fn validate_response(
        &self,
        response: &HomeRowsResponse,
    ) -> RepositoryResult<()> {
        self.validate()?;
        let wire = &response.wire;
        if wire.schema_version != HOME_ROWS_VERSION
            || wire.request_id != self.wire.request_id
            || wire.windows.len() != self.wire.windows.len()
            || !self.permits_stamp(&wire.stamp)
            || self
                .wire
                .expected
                .as_ref()
                .is_some_and(|s| s != &wire.stamp)
            || response
                .session_fence
                .as_ref()
                .is_some_and(|f| !f.is_current())
        {
            return Err(invalid());
        }
        for (request, row) in self.wire.windows.iter().zip(&wire.windows) {
            let profile = match request.row_key {
                HomeRowKey::ContinueWatching => {
                    HomeRowOrderingProfile::ContinueActivity
                }
                HomeRowKey::Library { .. } => {
                    HomeRowOrderingProfile::LibraryQuery
                }
                _ => HomeRowOrderingProfile::RecentNewestKnown,
            };
            if row.row_key != request.row_key
                || row.start != request.start
                || row.ordering_profile != profile
                || row.order_revision != HOME_ROWS_ORDER_REVISION
                || row.query_hash.is_empty()
                || row.query_hash.len() > 128
                || (!matches!(request.row_key, HomeRowKey::Library { .. })
                    && row.normalized_query.is_some())
                || !query_matches(request, row)
            {
                return Err(invalid());
            }
            match row.state {
                HomeRowWindowState::Ready | HomeRowWindowState::Empty => {
                    let total = row.total.ok_or_else(invalid)?;
                    let expected = total
                        .saturating_sub(request.start)
                        .min(u32::from(request.limit))
                        as usize;
                    if row.error.is_some()
                        || row.members.len() != expected
                        || (row.state == HomeRowWindowState::Empty)
                            != (total == 0)
                    {
                        return Err(invalid());
                    }
                }
                state => {
                    let code = match state {
                        HomeRowWindowState::Preparing => HOME_ROW_PREPARING,
                        HomeRowWindowState::Unsupported => HOME_ROW_UNSUPPORTED,
                        _ => HOME_ROW_FAILED,
                    };
                    if row.total.is_some()
                        || !row.members.is_empty()
                        || row.error.as_ref().is_none_or(|e| {
                            e.code != code
                                || e.retry_after_seconds
                                    != (state == HomeRowWindowState::Preparing)
                                        .then_some(HOME_ROW_RETRY_AFTER_SECONDS)
                        })
                    {
                        return Err(invalid());
                    }
                }
            }
            let mut ids = HashSet::new();
            for member in &row.members {
                if !matches!(
                    member.media_id,
                    MediaID::Movie(_) | MediaID::Series(_)
                ) || member.media_id.as_uuid().is_nil()
                    || member.library_id.0.is_nil()
                    || !self
                        .authority
                        .permitted_library_ids
                        .contains(&member.library_id)
                    || !ids.insert(member.media_id)
                    || match request.row_key {
                        HomeRowKey::Library {
                            library_id,
                            media_kind,
                        } => {
                            member.library_id != library_id
                                || !matches!(
                                    (media_kind, member.media_id),
                                    (
                                        HomeLibraryMediaKind::Movie,
                                        MediaID::Movie(_)
                                    ) | (
                                        HomeLibraryMediaKind::Series,
                                        MediaID::Series(_)
                                    )
                                )
                        }
                        HomeRowKey::RecentlyAddedMovies
                        | HomeRowKey::RecentlyReleasedMovies => {
                            !matches!(member.media_id, MediaID::Movie(_))
                        }
                        HomeRowKey::RecentlyAddedSeries
                        | HomeRowKey::RecentlyReleasedSeries => {
                            !matches!(member.media_id, MediaID::Series(_))
                        }
                        _ => false,
                    }
                    || member.summary.as_ref().is_some_and(|s| {
                        s.synopsis.as_ref().is_some_and(|s| {
                            s.chars().count() > MEDIA_CARDS_SYNOPSIS_CHARACTERS
                        }) || s.poster_iid.is_some_and(|id| id.is_nil())
                            || s.backdrop_iid.is_some_and(|id| id.is_nil())
                    })
                    || (request.row_key == HomeRowKey::ContinueWatching
                        && (member.watch.is_none()
                            || member.playback.is_none()))
                    || !valid_action(member)
                {
                    return Err(invalid());
                }
            }
        }
        Ok(())
    }
}
// Match retained simple-query semantics without relaxing the selected owner or
// kind. Unsupported features remain intact for an explicit per-row response.
fn normalized_query(
    key: HomeRowKey,
    query: Option<&CollectionBrowseQuery>,
) -> RepositoryResult<Option<CollectionBrowseQuery>> {
    let HomeRowKey::Library {
        library_id,
        media_kind,
    } = key
    else {
        return if query.is_none() {
            Ok(None)
        } else {
            Err(invalid())
        };
    };
    let kind = match media_kind {
        HomeLibraryMediaKind::Movie => MediaTypeFilter::Movie,
        HomeLibraryMediaKind::Series => MediaTypeFilter::Series,
    };
    let mut query = query.cloned().unwrap_or(CollectionBrowseQuery {
        filters: MediaFilters::default(),
        search: None,
        expression: None,
        sort: SortCriteria::default(),
    });
    if query
        .filters
        .library_ids
        .iter()
        .any(|id| *id != library_id.0)
        || query.filters.media_type.is_some_and(|value| value != kind)
    {
        return Err(invalid());
    }
    query.filters.library_ids = vec![library_id.0];
    query.filters.media_type = Some(kind);
    query.filters.genres = query
        .filters
        .genres
        .iter()
        .map(|g| g.trim().to_lowercase())
        .collect();
    query.filters.content_ratings =
        ferrex_core::api::types::filters::canonical_content_ratings(
            &query.filters.content_ratings,
        )
        .ok_or_else(invalid)?;
    query.filters.genres.sort();
    query.filters.genres.dedup();
    query.search = query.search.and_then(|mut search| {
        search.text = search.text.trim().into();
        (!search.text.is_empty()).then_some(search)
    });
    Ok(Some(query))
}
fn query_matches(
    request: &HomeRowWindowRequest,
    row: &HomeRowWindowResponse,
) -> bool {
    if !matches!(request.row_key, HomeRowKey::Library { .. }) {
        return row.normalized_query.is_none();
    }
    if row.normalized_query.is_none() {
        return matches!(
            row.state,
            HomeRowWindowState::Unsupported | HomeRowWindowState::Failed
        );
    }
    let Ok(expected) =
        normalized_query(request.row_key, request.query.as_ref())
    else {
        return false;
    };
    let Ok(actual) =
        normalized_query(row.row_key, row.normalized_query.as_ref())
    else {
        return false;
    };
    serde_json::to_value(expected).ok() == serde_json::to_value(actual).ok()
}
fn valid_action(member: &HomeRowMember) -> bool {
    if let Some(watch) = member.watch
        && (watch
            .progress
            .is_some_and(|v| !v.is_finite() || !(0.0..=1.0).contains(&v))
            || watch
                .position_seconds
                .is_some_and(|v| !v.is_finite() || v < 0.0)
            || watch
                .duration_seconds
                .is_some_and(|v| !v.is_finite() || v < 0.0))
    {
        return false;
    }
    let Some(target) = member.playback.as_ref() else {
        return true;
    };
    if target.library_id != member.library_id
        || target.media_id.as_uuid().is_nil()
        || target
            .resume_position_seconds
            .is_some_and(|v| !v.is_finite() || v < 0.0)
        || (target.hint == DiscoveryPlaybackHint::Resume
            && target.resume_position_seconds.is_none())
    {
        return false;
    }
    match (member.media_id, target.media_id) {
        (MediaID::Movie(card), MediaID::Movie(action)) => {
            card == action
                && target.parent_series_id.is_none()
                && target.hint != DiscoveryPlaybackHint::NextEpisode
        }
        (MediaID::Series(card), MediaID::Episode(_)) => {
            target.parent_series_id == Some(card)
        }
        _ => false,
    }
}
impl ApiClient {
    /// Capture before the future is queued; an eventual poll cannot adopt a new login.
    pub fn read_home_rows(
        &self,
        request: HomeRowsRequest,
    ) -> impl std::future::Future<Output = RepositoryResult<HomeRowsResponse>>
    + Send
    + 'static {
        let lineage = self.capture_native_lineage();
        let client = self.clone();
        async move {
            request.validate()?;
            let lineage = lineage.map_err(|_| invalid())?;
            let body =
                serde_json::to_vec(&request.wire).map_err(|_| invalid())?;
            let wire = tokio::time::timeout(
                Duration::from_secs(HOME_ROWS_DEADLINE_SECONDS),
                client.native_request_bounded(
                    &lineage,
                    reqwest::Method::POST,
                    ferrex_core::api::routes::v1::home::READ_ROWS,
                    &[],
                    Some(&body),
                    false,
                    HOME_ROWS_MAX_RESPONSE_BYTES,
                ),
            )
            .await
            .map_err(|_| invalid())?
            .map_err(|e| {
                e.status.map_or_else(invalid, |status| {
                    RepositoryError::HttpStatus {
                        status,
                        detail: e.to_string(),
                    }
                })
            })?;
            client
                .check_native_lineage(&lineage, Delivery::ReadOnly)
                .map_err(|_| invalid())?;
            let response = HomeRowsResponse {
                wire,
                session_fence: Some(CardSessionFence::new(client, lineage)),
            };
            request.validate_response(&response)?;
            Ok(response)
        }
    }
}

#[cfg(test)]
#[path = "home_rows_tests.rs"]
mod tests;
