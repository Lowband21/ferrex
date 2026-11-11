//! Explicit read-only Home data for isolated native presets. No production
//! fallback, catalogue scan, query evaluator or watch-state mutation lives here.
use crate::{
    home_rows::{HomeRowsRequest, HomeRowsResponse},
    media_cards::{CardSummaryRequest, CardSummaryResponse},
};
use ferrex_core::api::types::{
    catalog_indices::AllLibraryIndexStamp,
    collection_authoring::CollectionBrowseQuery,
    home_rows::*,
    media_cards::{
        MEDIA_CARDS_VERSION, ResolveMediaCardsResponse, ResolvedMediaCard,
    },
};
use ferrex_player_foundation::repository::RepositoryResult;

#[derive(Debug, Clone)]
pub struct HomeRowFixture {
    pub key: HomeRowKey,
    /// Only this exact declared query is supported by the fixture.
    pub query: Option<CollectionBrowseQuery>,
    pub members: Vec<HomeRowMember>,
}

#[derive(Debug, Clone)]
pub struct HomeRowsFixture {
    pub stamp: AllLibraryIndexStamp,
    pub rows: Vec<HomeRowFixture>,
}

impl HomeRowsFixture {
    pub(super) fn read(
        &self,
        request: HomeRowsRequest,
    ) -> RepositoryResult<HomeRowsResponse> {
        request.validate()?;
        let windows = request
            .wire
            .windows
            .iter()
            .map(|window| {
                let declared = self.rows.iter().enumerate().find(|(_, row)| {
                    row.key == window.row_key
                        && serde_json::to_value(&row.query)
                            .ok()
                            .zip(serde_json::to_value(&window.query).ok())
                            .is_some_and(|(declared, requested)| {
                                declared == requested
                            })
                });
                let (query_hash, total, members, query) = match declared {
                    Some((index, row)) => (
                        format!("native-home-fixture-v1:{index}"),
                        Some(row.members.len() as u32),
                        row.members
                            .iter()
                            .skip(window.start as usize)
                            .take(usize::from(window.limit))
                            .cloned()
                            .collect(),
                        row.query.clone(),
                    ),
                    None => (
                        "native-home-fixture-v1:unsupported".into(),
                        None,
                        Vec::new(),
                        None,
                    ),
                };
                HomeRowWindowResponse {
                    row_key: window.row_key,
                    normalized_query: query,
                    query_hash,
                    ordering_profile: match window.row_key {
                        HomeRowKey::ContinueWatching => {
                            HomeRowOrderingProfile::ContinueActivity
                        }
                        HomeRowKey::Library { .. } => {
                            HomeRowOrderingProfile::LibraryQuery
                        }
                        _ => HomeRowOrderingProfile::RecentNewestKnown,
                    },
                    order_revision: HOME_ROWS_ORDER_REVISION,
                    total,
                    start: window.start,
                    state: match total {
                        Some(0) => HomeRowWindowState::Empty,
                        Some(_) => HomeRowWindowState::Ready,
                        None => HomeRowWindowState::Unsupported,
                    },
                    members,
                    error: total.is_none().then(|| HomeRowWindowError {
                        code: HOME_ROW_UNSUPPORTED.into(),
                        retry_after_seconds: None,
                    }),
                }
            })
            .collect();
        let response = HomeRowsResponse {
            wire: ReadHomeRowsResponse {
                schema_version: HOME_ROWS_VERSION,
                request_id: request.wire.request_id,
                stamp: self.stamp.clone(),
                windows,
            },
            session_fence: None,
        };
        request.validate_response(&response)?;
        Ok(response)
    }

    pub(super) fn cards(
        &self,
        request: CardSummaryRequest,
    ) -> RepositoryResult<CardSummaryResponse> {
        request.validate()?;
        let response = CardSummaryResponse {
            wire: ResolveMediaCardsResponse {
                schema_version: MEDIA_CARDS_VERSION,
                request_id: request.wire.request_id,
                stamp: self.stamp.clone(),
                items: request
                    .wire
                    .media_ids
                    .iter()
                    .map(|id| {
                        let member =
                            self.rows.iter().flat_map(|row| &row.members).find(
                                |member| {
                                    member.media_id == *id
                                        && request
                                            .authority
                                            .permitted_library_ids
                                            .contains(&member.library_id)
                                        && member.summary.is_some()
                                },
                            );
                        ResolvedMediaCard {
                            media_id: *id,
                            library_id: member.map(|m| m.library_id),
                            summary: member.and_then(|m| m.summary.clone()),
                        }
                    })
                    .collect(),
            },
            session_fence: None,
        };
        request.validate_response(&response)?;
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        services::api::ApiService, testing::stubs::api::TestApiService,
    };
    use ferrex_core::{
        api::types::discovery::{
            DiscoveryPlaybackHint, DiscoveryWatchState, DiscoveryWatchSummary,
        },
        domain::content_access::ContentAccessSnapshot,
    };
    use ferrex_model::{EpisodeID, LibraryId, MediaID, SeriesID};
    use uuid::Uuid;

    #[tokio::test]
    async fn isolated_home_keeps_exact_episode_target_and_bounds_authorized_reads()
     {
        let api = TestApiService::new("http://127.0.0.1:9");
        assert!(api.card_capabilities().await.is_err());
        let library = LibraryId(Uuid::from_u128(1));
        let series = SeriesID(Uuid::from_u128(2));
        let episode = EpisodeID(Uuid::from_u128(3));
        let now = chrono::Utc::now();
        let grant = ContentAccessSnapshot {
            account_id: Uuid::from_u128(4),
            server_id: Uuid::from_u128(5),
            policy_revision: 1,
            corpus_revision: 1,
            permitted_library_ids: vec![library],
            verified_at: now,
            expires_at: now + chrono::Duration::hours(1),
        };
        let target = HomeRowPlaybackTarget {
            media_id: MediaID::Episode(episode),
            library_id: library,
            parent_series_id: Some(series),
            hint: DiscoveryPlaybackHint::Resume,
            resume_position_seconds: Some(75.0),
        };
        api.set_home_rows_fixture(HomeRowsFixture {
            stamp: AllLibraryIndexStamp {
                account_id: grant.account_id,
                server_id: grant.server_id,
                policy_revision: 1,
                corpus_revision: 1,
                catalog_sequence: 1,
                watch_sequence: 1,
            },
            rows: vec![HomeRowFixture {
                key: HomeRowKey::ContinueWatching,
                query: None,
                members: vec![HomeRowMember {
                    media_id: MediaID::Series(series),
                    library_id: library,
                    summary: None,
                    watch: Some(DiscoveryWatchSummary {
                        state: DiscoveryWatchState::InProgress,
                        progress: Some(0.25),
                        position_seconds: Some(75.0),
                        duration_seconds: Some(300.0),
                        last_watched_epoch_seconds: Some(1),
                    }),
                    playback: Some(target.clone()),
                }],
            }],
        });
        assert!(api.card_capabilities().await.unwrap().home_row_windows);
        let mut request = HomeRowsRequest {
            authority: crate::testing::stubs::api::access_receipt(grant),
            wire: ReadHomeRowsRequest {
                schema_version: HOME_ROWS_VERSION,
                request_id: Uuid::new_v4(),
                expected: None,
                windows: vec![HomeRowWindowRequest {
                    row_key: HomeRowKey::ContinueWatching,
                    query: None,
                    start: 0,
                    limit: 1,
                }],
            },
        };
        let response = api.read_home_rows(request.clone()).await.unwrap();
        request.validate_response(&response).unwrap();
        assert_eq!(
            response.wire.windows[0].members[0].media_id,
            MediaID::Series(series)
        );
        assert_eq!(
            response.wire.windows[0].members[0].playback.as_ref(),
            Some(&target)
        );
        request.wire.windows[0].limit = 0;
        let counts = api.read_home_rows(request.clone()).await.unwrap();
        assert_eq!(counts.wire.windows[0].total, Some(1));
        assert!(counts.wire.windows[0].members.is_empty());
        request.wire.windows[0].limit = 1;
        request.wire.windows[0].start = 5;
        assert!(
            api.read_home_rows(request.clone())
                .await
                .unwrap()
                .wire
                .windows[0]
                .members
                .is_empty()
        );
        request.wire.windows[0].start = 0;
        crate::testing::stubs::api::edit_receipt(&mut request.authority, |a| {
            a.permitted_library_ids.clear()
        });
        assert!(api.read_home_rows(request.clone()).await.is_err());
        crate::testing::stubs::api::edit_receipt(&mut request.authority, |a| {
            a.permitted_library_ids.push(library)
        });
        crate::testing::stubs::api::edit_receipt(&mut request.authority, |a| {
            a.account_id = Uuid::new_v4()
        });
        assert!(api.read_home_rows(request).await.is_err());
    }
}
