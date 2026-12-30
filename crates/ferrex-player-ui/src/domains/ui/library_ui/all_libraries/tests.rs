use super::*;
use ferrex_core::{
    domain::content_access::ContentAccessSnapshot,
    domain::users::rbac::UserPermissions,
    player_prelude::{LibraryId, MovieID, SeriesID},
};
use ferrex_player_api::{services::api::ApiService, testing::TestApiService};
use ferrex_player_auth::{AuthenticationFlow, types::AuthenticationMode};

pub(super) async fn state() -> State {
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let user = api.fetch_current_user().await.unwrap();
    let mut state = State::new("http://127.0.0.1:9".into());
    state.api_service = api;
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.user_permissions = Some(UserPermissions {
        user_id: user.id,
        ..Default::default()
    });
    state.content_access =
        Some(ferrex_player_api::testing::stubs::api::access_receipt(
            ContentAccessSnapshot {
                account_id: user.id,
                server_id: Uuid::from_u128(12),
                policy_revision: 1,
                corpus_revision: 1,
                permitted_library_ids: vec![
                    LibraryId(Uuid::from_u128(1)),
                    LibraryId(Uuid::from_u128(2)),
                ],
                verified_at: chrono::Utc::now(),
                expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
            },
        ));
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user,
        mode: AuthenticationMode::Online,
    };
    crate::connection::testing::bind(&mut state);
    state.domains.ui.state.scope = Scope::BrowseAll;
    drop(library_surface::card_summaries::reconcile(&mut state));
    let request =
        library_surface::card_summaries::pending_capabilities(&state).unwrap();
    let authority =
        crate::domains::library::startup::SessionScope::capture(&state)
            .unwrap();
    drop(library_surface::card_summaries::update(
        &mut state,
        library_surface::card_summaries::Message::CapabilitiesLoaded(
            request,
            authority,
            Ok(ferrex_player_api::media_cards::CardCapabilities {
                supported: false,
                library_scoped_indices: false,
                session_fence: None,
                home_row_windows: false,
            }),
        ),
    ));
    state
}
pub(super) fn response(state: &State) -> AllLibraryIndicesResponse {
    let grant = state.content_access.as_ref().unwrap();
    let movie = MediaID::Movie(MovieID(Uuid::from_u128(21)));
    let normalized_query = CollectionBrowseQuery {
        filters: ferrex_core::query::types::MediaFilters {
            library_ids: grant
                .permitted_library_ids
                .iter()
                .map(|id| id.0)
                .collect(),
            ..Default::default()
        },
        sort: Default::default(),
        search: None,
        expression: None,
    };
    let ids =
        vec![movie, MediaID::Series(SeriesID(Uuid::from_u128(21))), movie];
    let observation=BrowseCollectionObservation {query_hash:ferrex_core::application::lab_selection::canonical_hash(&normalized_query).unwrap(),ordered_membership_hash:ferrex_core::application::lab_selection::canonical_hash(&ids).unwrap(),member_count:3,authority:ferrex_core::api::types::collection_authoring::CollectionAuthoringAuthority {server_id:grant.server_id,policy_revision:grant.policy_revision,corpus_revision:grant.corpus_revision}};
    AllLibraryIndicesResponse {
        sort_groups: vec![],
        sort_values: vec![],
        schema_version: 1,
        request_id: pending_request(state).unwrap(),
        stamp: AllLibraryIndexStamp {
            account_id: grant.account_id,
            server_id: grant.server_id,
            policy_revision: 1,
            corpus_revision: 1,
            catalog_sequence: 1,
            watch_sequence: 1,
        },
        items: vec![
            CatalogIndexEntry {
                media_id: movie,
                library_id: grant.permitted_library_ids[1],
            },
            CatalogIndexEntry {
                media_id: MediaID::Series(SeriesID(Uuid::from_u128(21))),
                library_id: grant.permitted_library_ids[0],
            },
            CatalogIndexEntry {
                media_id: movie,
                library_id: grant.permitted_library_ids[0],
            },
        ],
        movies: vec![2, 0],
        series: vec![1],
        counts: CatalogPartitionCounts {
            movies: CatalogPartitionCount {
                total: 10,
                matched: 2,
            },
            series: CatalogPartitionCount {
                total: 8,
                matched: 1,
            },
        },
        complete: true,
        normalized_query: Some(normalized_query),
        observation: Some(observation),
    }
}
#[tokio::test]
async fn captions_follow_typed_occurrences_through_both_partitions() {
    let mut state = state().await;
    drop(reconcile(&mut state));
    let mut answer = response(&state);
    // Two libraries share a movie ID. A series shares its raw UUID too.
    // The returned positions are [2, 0] for movies and [1] for series.
    answer.sort_values = vec![Some(720), None, Some(2160)];
    let authority = ContentTaskAuthority::capture(&state).unwrap();
    drop(loaded(&mut state, answer.request_id, authority, Ok(answer)));
    let index = applied(&state).unwrap();
    assert_eq!(index.sort_values, [Some(2160), Some(720), None]);
    assert!(index.sort_groups.is_empty());
}

#[tokio::test]
async fn cursor_keeps_the_same_initial_distinct_across_partition_boundaries() {
    let mut state = state().await;
    drop(reconcile(&mut state));
    let mut answer = response(&state);
    answer.sort_groups = vec![
        CatalogSortGroup {
            start: 0,
            label: "A".into(),
        },
        CatalogSortGroup {
            start: 2,
            label: "C".into(),
        },
    ];
    // A legacy unsorted permutation must not attach a false run to a card.
    assert!(library_surface::cursor::project(&answer).is_empty());
    answer.movies = vec![0, 2];
    let authority = ContentTaskAuthority::capture(&state).unwrap();
    drop(loaded(&mut state, answer.request_id, authority, Ok(answer)));
    let groups = &applied(&state).unwrap().sort_groups;
    assert_eq!(
        groups
            .iter()
            .map(|g| (g.label.as_str(), g.start, g.count, g.series))
            .collect::<Vec<_>>(),
        [("A", 0, 1, false), ("C", 1, 1, false), ("A", 2, 1, true)]
    );
}

fn install(state: &mut State) {
    drop(reconcile(state));
    let response = response(state);
    let request = response.request_id;
    let authority = ContentTaskAuthority::capture(state).unwrap();
    drop(loaded(state, request, authority, Ok(response)));
    assert!(applied(state).is_some());
}
/// D6: an index naming a newer access policy than the grant it was asked
/// under is refused, and the lifecycle verifies access at once rather than
/// at its next routine check.
#[tokio::test]
async fn an_index_naming_a_newer_policy_asks_the_lifecycle_to_verify_access_now()
 {
    use futures::StreamExt;
    let mut state = state().await;
    drop(reconcile(&mut state));
    let mut response = response(&state);
    response.stamp.policy_revision += 1;
    let request = response.request_id;
    let authority = ContentTaskAuthority::capture(&state).unwrap();
    let task = super::super::update::update_library_ui(
        &mut state,
        super::super::LibraryUiMessage::AllLibrariesLoaded(
            request,
            authority,
            Ok(response.into()),
        ),
    )
    .task;
    assert!(applied(&state).is_none());
    let mut stale = None;
    let mut actions = iced_runtime::task::into_stream(task).unwrap();
    while let Some(action) = actions.next().await {
        if let iced_runtime::Action::Output(DomainMessage::Connection(
            message @ crate::connection::Message::AccessStale { .. },
        )) = action
        {
            stale = Some(message);
        }
    }
    assert_eq!(crate::connection::testing::requested(&state), None);
    let reported = crate::connection::update(
        &mut state,
        stale.expect("the answer reports AccessStale"),
    );
    drop(crate::connection::settle(&mut state, reported));
    assert_eq!(
        crate::connection::testing::requested(&state),
        Some("verify")
    );
}

#[tokio::test]
async fn server_partition_order_is_retained_through_redraws_and_draft_edits() {
    let mut state = state().await;
    install(&mut state);
    let installed = retained(&state).applied.as_ref().unwrap().clone();
    assert_eq!(
        installed.index.movies[0].library_id,
        LibraryId(Uuid::from_u128(1))
    );
    assert_eq!(
        installed.index.movies[1].library_id,
        LibraryId(Uuid::from_u128(2))
    );
    assert_eq!(installed.counts.movies.total, 10);
    for i in 0..30 {
        state.window_size.width = 900.0 + i as f32;
        state
            .domains
            .ui
            .state
            .library_surfaces
            .surface_mut(library_surface::SurfaceId::BrowseAll)
            .scroll_y = i as f32 * 700.0;
        drop(reconcile(&mut state));
        assert!(pending_request(&state).is_none());
        assert!(Arc::ptr_eq(
            &installed,
            retained(&state).applied.as_ref().unwrap()
        ));
    }
    state
        .domains
        .ui
        .state
        .selected_genres
        .push(ferrex_core::player_prelude::UiGenre::Drama);
    capture(&mut state);
    drop(reconcile(&mut state));
    assert!(pending_request(&state).is_none());
    assert!(installed.filters.genres.is_empty());
    assert_eq!(draft_spec(&state).genres, vec!["Drama"]);
    drop(submit(&mut state, true));
    assert!(pending_request(&state).is_some());
}
#[tokio::test]
async fn newer_query_and_catalog_changes_fence_late_index_results() {
    let mut state = state().await;
    drop(reconcile(&mut state));
    let old = response(&state);
    let authority = ContentTaskAuthority::capture(&state).unwrap();
    state.domains.ui.state.sort_by = SortBy::Rating;
    drop(submit(&mut state, false));
    let newer = pending_request(&state).unwrap();
    assert_ne!(newer, old.request_id);
    drop(loaded(
        &mut state,
        old.request_id,
        authority.clone(),
        Ok(old),
    ));
    assert_eq!(pending_request(&state), Some(newer));
    assert!(applied(&state).is_none());
    let old = response(&state);
    invalidate(&mut state);
    drop(loaded(&mut state, old.request_id, authority, Ok(old)));
    assert_ne!(pending_request(&state), Some(newer));
    assert!(applied(&state).is_none());
}
#[tokio::test]
async fn account_api_grant_revision_scope_and_expiry_invalidate_retained_ids() {
    for change in 0..6 {
        let mut state = state().await;
        install(&mut state);
        let old = retained(&state).applied.as_ref().unwrap().clone();
        match change {
            0 => {
                state.api_service =
                    Arc::new(TestApiService::new("http://127.0.0.1:9"))
            }
            1 => state.server_url = "http://another.invalid".into(),
            2 => ferrex_player_api::testing::stubs::api::edit_receipt(
                state.content_access.as_mut().unwrap(),
                |a| a.policy_revision += 1,
            ),
            3 => ferrex_player_api::testing::stubs::api::edit_receipt(
                state.content_access.as_mut().unwrap(),
                |a| a.corpus_revision += 1,
            ),
            4 => ferrex_player_api::testing::stubs::api::edit_receipt(
                state.content_access.as_mut().unwrap(),
                |a| a.permitted_library_ids.pop().map(|_| ()).unwrap(),
            ),
            _ => ferrex_player_api::testing::stubs::api::edit_receipt(
                state.content_access.as_mut().unwrap(),
                |a| {
                    a.expires_at =
                        chrono::Utc::now() - chrono::Duration::seconds(1)
                },
            ),
        }
        crate::connection::testing::bind(&mut state);
        assert!(applied(&state).is_none());
        drop(reconcile(&mut state));
        assert!(retained(&state).applied.is_none());
        assert!(!old.authority.is_current(&state));
    }
}
#[tokio::test]
async fn malformed_incomplete_denied_or_mixed_stamp_indexes_are_never_installed()
 {
    for change in 0..13 {
        let mut state = state().await;
        drop(reconcile(&mut state));
        let mut response = response(&state);
        match change {
            0 => response.movies = vec![0, 0],
            1 => response.movies[0] = 99,
            2 => response.movies[0] = 1,
            3 => response.counts.movies.matched = 9,
            4 => response.complete = false,
            5 => response.stamp.server_id = Uuid::new_v4(),
            6 => response.items[0].library_id = LibraryId(Uuid::new_v4()),
            7 => response.schema_version = 99,
            8 => response.request_id = Uuid::new_v4(),
            9 => {
                response.normalized_query = None;
                response.observation = None;
            }
            10 => {
                response.normalized_query.as_mut().unwrap().sort.secondary =
                    Some(SortBy::Rating)
            }
            11 => {
                response.normalized_query.as_mut().unwrap().search =
                    Some(ferrex_core::query::types::SearchQuery {
                        text: "different".into(),
                        fields: vec![
                            ferrex_core::query::types::SearchField::Title,
                        ],
                        fuzzy: true,
                    })
            }
            _ => {
                response
                    .observation
                    .as_mut()
                    .unwrap()
                    .ordered_membership_hash = "different".into()
            }
        }
        let request = pending_request(&state).unwrap();
        let authority = ContentTaskAuthority::capture(&state).unwrap();
        drop(loaded(&mut state, request, authority, Ok(response)));
        assert!(applied(&state).is_none(), "case {change}");
        assert!(retained(&state).error.is_some());
        drop(reconcile(&mut state));
        assert!(
            pending_request(&state).is_none(),
            "errors must not create redraw request loops"
        );
    }
}

#[tokio::test]
async fn canonical_genres_and_blank_search_accept_server_normalization_but_not_changed_filters()
 {
    for changed in [false, true] {
        let mut state = state().await;
        let authority = ContentTaskAuthority::capture(&state).unwrap();
        let mut filters = FilterDraft::default()
            .all_spec(SortBy::Title, SortOrder::Ascending);
        filters.genres = vec!["  Action ".into(), "ACTION".into()];
        filters.content_ratings = vec!["PG".into(), "TV-14".into()];
        filters.search = Some("   ".into());
        drop(start(&mut state, authority.clone(), filters));
        let mut response = response(&state);
        response
            .normalized_query
            .as_mut()
            .unwrap()
            .filters
            .content_ratings = vec!["PG".into(), "TV-14".into()];
        response.normalized_query.as_mut().unwrap().filters.genres =
            vec![if changed { "comedy" } else { "action" }.into()];
        response.observation.as_mut().unwrap().query_hash =
            ferrex_core::application::lab_selection::canonical_hash(
                response.normalized_query.as_ref().unwrap(),
            )
            .unwrap();
        let request = response.request_id;
        drop(loaded(&mut state, request, authority, Ok(response)));
        assert_eq!(applied(&state).is_some(), !changed);
    }
}
