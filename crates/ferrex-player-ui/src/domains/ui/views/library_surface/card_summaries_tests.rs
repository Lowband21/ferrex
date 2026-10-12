use super::*;
use ferrex_core::{
    api::types::catalog_indices::{
        CatalogPartitionCount, CatalogPartitionCounts,
    },
    domain::content_access::ContentAccessSnapshot,
    player_prelude::{MovieID, SeriesID},
};
use ferrex_player_api::{services::api::ApiService, testing::TestApiService};
use ferrex_player_auth::{AuthenticationFlow, types::AuthenticationMode};
use std::sync::Arc;

async fn fixture(count: usize) -> State {
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let user = api.fetch_current_user().await.unwrap();
    let mut state = State::new("http://127.0.0.1:9".into());
    state.api_service = api;
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user: user.clone(),
        mode: AuthenticationMode::Online,
    };
    let now = chrono::Utc::now();
    state.content_access = Some(ContentAccessSnapshot {
        account_id: user.id,
        server_id: Uuid::from_u128(2),
        policy_revision: 3,
        corpus_revision: 4,
        permitted_library_ids: vec![LibraryId(Uuid::from_u128(5))],
        verified_at: now,
        expires_at: now + chrono::Duration::hours(1),
    });
    state.domains.ui.state.scope = Scope::BrowseAll;
    state.domains.ui.state.view = ViewState::Library;
    state.window_size = iced::Size::new(1280., 900.);
    let authority = ContentTaskAuthority::capture(&state).unwrap();
    let grant = authority.snapshot.as_ref().unwrap();
    let stamp = AllLibraryIndexStamp {
        account_id: grant.account_id,
        server_id: grant.server_id,
        policy_revision: 3,
        corpus_revision: 4,
        catalog_sequence: 7,
        watch_sequence: 8,
    };
    let keys = (0..count)
        .map(|i| super::super::MediaKey {
            library_id: grant.permitted_library_ids[0],
            media_id: if i == 1 {
                MediaID::Series(SeriesID(Uuid::from_u128(10)))
            } else {
                MediaID::Movie(MovieID(Uuid::from_u128(10 + i as u128)))
            },
        })
        .collect();
    (&mut super::super::retained_mut(&mut state).browse_all).applied =
        Some(Arc::new(all_libraries::AppliedIndex {
            authority,
            request: Uuid::new_v4(),
            filters: all_libraries::draft_spec(&state),
            stamp,
            counts: CatalogPartitionCounts {
                movies: CatalogPartitionCount {
                    total: count,
                    matched: count,
                },
                series: CatalogPartitionCount {
                    total: 0,
                    matched: 0,
                },
            },
            normalized_query: None,
            observation: None,
            index: super::super::index::BrowseIndex {
                movies: keys,
                series: vec![],
            },
        }));
    drop(reconcile(&mut state));
    state
}
fn capability(state: &mut State, supported: bool) {
    let request = cache(state).capability_request.unwrap();
    let login = cache(state).login.clone().unwrap();
    drop(update(
        state,
        Message::CapabilitiesLoaded(
            request,
            login,
            Ok(CardCapabilities {
                supported,
                library_scoped_indices: true,
                session_fence: None,
                home_row_windows: false,
            }),
        ),
    ));
}
fn response(flight: &Flight) -> CardSummaryResponse {
    CardSummaryResponse {
        session_fence: None,
        wire: ferrex_core::api::types::media_cards::ResolveMediaCardsResponse {
            schema_version: 1,
            request_id: flight.request.wire.request_id,
            stamp: flight.request.wire.expected.clone().unwrap(),
            items: flight
                .expected
                .iter()
                .map(|(id, library)| ResolvedMediaCard {
                    media_id: *id,
                    library_id: *library,
                    summary: Some(MediaCardSummary {
                        title: format!("Title {id:?}"),
                        year: Some(2026),
                        synopsis: Some("Distinct Unicode synopsis 界".into()),
                        poster_iid: Some(Uuid::from_u128(80)),
                        backdrop_iid: Some(Uuid::from_u128(81)),
                        theme_color: None,
                        available_seasons: None,
                        number_of_seasons: None,
                    }),
                })
                .collect(),
        },
    }
}
fn ids(state: &State) -> Vec<MediaID> {
    all_libraries::applied(state)
        .unwrap()
        .index
        .movies
        .iter()
        .take(2)
        .map(|m| m.media_id)
        .collect()
}
#[tokio::test]
async fn unknown_failed_and_explicit_legacy_capabilities_stay_distinct() {
    let mut state = fixture(2).await;
    let ids = ids(&state);
    assert_eq!(support(&state), None);
    drop(ensure(&mut state, ids.clone()));
    assert!(cache(&state).flight.is_none());
    let request = cache(&state).capability_request.unwrap();
    let login = cache(&state).login.clone().unwrap();
    drop(update(
        &mut state,
        Message::CapabilitiesLoaded(request, login, Err("offline".into())),
    ));
    assert_eq!(support(&state), None);
    assert!(capability_error(&state).is_some());
    drop(ensure(&mut state, ids.clone()));
    assert!(cache(&state).flight.is_none());
    drop(update(&mut state, Message::Retry));
    drop(reconcile(&mut state));
    capability(&mut state, false);
    assert_eq!(support(&state), Some(false));
    drop(ensure(&mut state, ids));
    assert!(cache(&state).flight.is_none());
}
#[tokio::test]
async fn one_shared_cache_preserves_typed_lookup_owner_denial_and_grant_fences()
{
    let mut state = fixture(2).await;
    capability(&mut state, true);
    let ids = ids(&state);
    drop(ensure(&mut state, ids.clone()));
    let flight = cache(&state).flight.clone().unwrap();
    assert_eq!(flight.request.wire.media_ids, ids);
    let mut reply = response(&flight);
    reply.wire.items[1].library_id = None;
    reply.wire.items[1].summary = None;
    drop(update(&mut state, Message::Loaded(flight, Ok(reply))));
    let owner = state.content_access.as_ref().unwrap().permitted_library_ids[0];
    assert!(
        lookup(&state, ids[0], Some(owner))
            .unwrap()
            .summary
            .is_some()
    );
    assert!(
        lookup(&state, ids[1], Some(owner))
            .unwrap()
            .summary
            .is_none()
    );
    assert!(
        lookup(&state, ids[0], Some(LibraryId(Uuid::from_u128(90))))
            .unwrap()
            .summary
            .is_none()
    );
    assert!(
        state.media_repo.read().is_none(),
        "presentation cards cannot populate canonical Media"
    );
    drop(ensure(&mut state, ids.clone()));
    assert!(
        cache(&state).flight.is_none(),
        "negative reply is cached without retry loops"
    );
    state.content_access.as_mut().unwrap().policy_revision += 1;
    assert!(lookup(&state, ids[0], Some(owner)).is_none());
    drop(reconcile(&mut state));
    assert!(cache(&state).entries.is_empty());
}
#[tokio::test]
async fn reordered_or_late_query_replies_do_not_publish_partial_summaries() {
    let mut state = fixture(2).await;
    capability(&mut state, true);
    let ids = ids(&state);
    drop(ensure(&mut state, ids.clone()));
    let flight = cache(&state).flight.clone().unwrap();
    let mut reply = response(&flight);
    reply.wire.items.swap(0, 1);
    drop(update(&mut state, Message::Loaded(flight, Ok(reply))));
    assert!(cache(&state).entries.is_empty());
    assert!(error(&state).is_some());
    drop(update(&mut state, Message::Retry));
    drop(ensure(&mut state, ids));
    let flight = cache(&state).flight.clone().unwrap();
    let reply = response(&flight);
    Arc::get_mut(
        (&mut super::super::retained_mut(&mut state).browse_all)
            .applied
            .as_mut()
            .unwrap(),
    )
    .unwrap()
    .request = Uuid::new_v4();
    drop(update(&mut state, Message::Loaded(flight, Ok(reply))));
    assert!(cache(&state).entries.is_empty());
}
#[tokio::test]
async fn summary_requests_are_bounded_and_complete_stamp_change_hides_old_cards()
 {
    let mut state = fixture(400).await;
    capability(&mut state, true);
    let all_ids = all_libraries::applied(&state)
        .unwrap()
        .index
        .movies
        .iter()
        .map(|m| m.media_id)
        .collect::<Vec<_>>();
    super::super::retained_mut(&mut state)
        .surface_mut(SurfaceId::BrowseAll)
        .viewport_height = 100_000.;
    drop(ensure(&mut state, all_ids));
    let flight = cache(&state).flight.clone().unwrap();
    assert_eq!(flight.request.wire.media_ids.len(), 50);
    let reply = response(&flight);
    let id = flight.request.wire.media_ids[0];
    drop(update(&mut state, Message::Loaded(flight, Ok(reply))));
    assert!(lookup(&state, id, None).is_some());
    Arc::get_mut(
        (&mut super::super::retained_mut(&mut state).browse_all)
            .applied
            .as_mut()
            .unwrap(),
    )
    .unwrap()
    .stamp
    .watch_sequence += 1;
    assert!(lookup(&state, id, None).is_none());
    drop(reconcile(&mut state));
    assert!(cache(&state).entries.is_empty());
}

#[tokio::test]
async fn scrolling_a_large_index_keeps_only_bounded_summary_payloads() {
    let mut state = fixture(400).await;
    capability(&mut state, true);
    let geometry = super::super::super::library::geometry(
        &state,
        super::super::ViewMode::Wide,
        state.window_size.width,
    );
    let mut disclosed = HashSet::new();
    for start in (0..350).step_by(40) {
        let surface = super::super::retained_mut(&mut state)
            .surface_mut(SurfaceId::BrowseAll);
        surface.viewport_height = 100_000.;
        surface.scroll_y =
            (start / geometry.columns) as f32 * geometry.row_height;
        let surface =
            &super::super::retained(&state).surfaces[&SurfaceId::BrowseAll];
        let ids = all_libraries::applied(&state)
            .unwrap()
            .index
            .visible(geometry, surface, 50)
            .into_iter()
            .map(|m| m.media_id)
            .collect();
        drop(ensure(&mut state, ids));
        let flight = cache(&state).flight.clone().unwrap();
        disclosed.extend(flight.request.wire.media_ids.iter().copied());
        let reply = response(&flight);
        drop(update(&mut state, Message::Loaded(flight, Ok(reply))));
        assert!(cache(&state).entries.len() <= MAX_ENTRIES);
        assert!(cache(&state).bytes <= MAX_BYTES);
    }
    assert!(
        disclosed.len() > MAX_ENTRIES,
        "exercise real response-driven eviction across scroll windows"
    );
    assert_eq!(cache(&state).entries.len(), MAX_ENTRIES);
    assert!(state.media_repo.read().is_none());
}

#[tokio::test]
async fn disconnected_scrolling_stops_until_explicit_retry_and_bounds_failure_state()
 {
    let mut state = fixture(400).await;
    capability(&mut state, true);
    super::super::retained_mut(&mut state)
        .surface_mut(SurfaceId::BrowseAll)
        .viewport_height = 100_000.;
    let all_ids = all_libraries::applied(&state)
        .unwrap()
        .index
        .movies
        .iter()
        .map(|m| m.media_id)
        .collect::<Vec<_>>();
    drop(ensure(&mut state, all_ids.clone()));
    let flight = cache(&state).flight.clone().unwrap();
    drop(update(
        &mut state,
        Message::Loaded(flight, Err("disconnected".into())),
    ));
    for page in 1..200 {
        super::super::retained_mut(&mut state)
            .surface_mut(SurfaceId::BrowseAll)
            .scroll_y = page as f32 * 100.;
        drop(ensure(&mut state, all_ids.clone()));
        assert!(cache(&state).flight.is_none());
        assert!(cache(&state).failed.len() <= MEDIA_CARDS_LIMIT);
    }
    drop(update(&mut state, Message::Retry));
    super::super::retained_mut(&mut state)
        .surface_mut(SurfaceId::BrowseAll)
        .scroll_y = 0.;
    drop(ensure(&mut state, all_ids));
    assert!(cache(&state).flight.is_some());
}

#[tokio::test]
async fn collection_capability_completion_and_retry_admit_summaries_without_scrolling()
 {
    use crate::domains::ui::library_ui::update_library_ui;
    let (mut state, collection, _) =
        crate::domains::ui::collections::hydration::tests::fixture(400).await;
    *cache_mut(&mut state) = Cache::default();
    drop(reconcile(&mut state));
    assert!(cache(&state).flight.is_none());
    let request = cache(&state).capability_request.unwrap();
    let login = cache(&state).login.clone().unwrap();
    drop(update_library_ui(
        &mut state,
        LibraryUiMessage::CardSummaries(Message::CapabilitiesLoaded(
            request,
            login,
            Ok(CardCapabilities {
                supported: true,
                library_scoped_indices: true,
                session_fence: None,
                home_row_windows: false,
            }),
        )),
    ));
    let first = cache(&state)
        .flight
        .clone()
        .expect("capability completion wakes the collection presentation");
    assert!(first.request.wire.media_ids.len() <= MEDIA_CARDS_LIMIT);
    drop(update_library_ui(
        &mut state,
        LibraryUiMessage::CardSummaries(Message::Loaded(
            first,
            Err("disconnected".into()),
        )),
    ));
    assert!(cache(&state).flight.is_none());
    drop(update_library_ui(
        &mut state,
        LibraryUiMessage::CardSummaries(Message::Retry),
    ));
    let flight = cache(&state)
        .flight
        .clone()
        .expect("Retry wakes presentation without a scroll event");
    let grant = flight.authority.snapshot.as_ref().unwrap();
    let reply = CardSummaryResponse {
        session_fence: None,
        wire: ferrex_core::api::types::media_cards::ResolveMediaCardsResponse {
            schema_version: 1,
            request_id: flight.request.wire.request_id,
            stamp: AllLibraryIndexStamp {
                account_id: grant.account_id,
                server_id: grant.server_id,
                policy_revision: grant.policy_revision,
                corpus_revision: grant.corpus_revision,
                catalog_sequence: 7,
                watch_sequence: 8,
            },
            items: flight
                .request
                .wire
                .media_ids
                .iter()
                .map(|id| ResolvedMediaCard {
                    media_id: *id,
                    library_id: Some(grant.permitted_library_ids[0]),
                    summary: Some(MediaCardSummary {
                        title: format!("Summary {id}"),
                        year: Some(2026),
                        synopsis: Some("Visible summary".into()),
                        poster_iid: Some(Uuid::from_u128(80)),
                        backdrop_iid: Some(Uuid::from_u128(81)),
                        theme_color: None,
                        available_seasons: None,
                        number_of_seasons: None,
                    }),
                })
                .collect(),
        },
    };
    let id = flight.request.wire.media_ids[0];
    drop(update_library_ui(
        &mut state,
        LibraryUiMessage::CardSummaries(Message::Loaded(flight, Ok(reply))),
    ));
    assert!(
        lookup(&state, id, None)
            .unwrap()
            .summary
            .unwrap()
            .poster_iid
            .is_some()
    );
    assert!(
        cache(&state).flight.is_none(),
        "completion reuses the same cached visible window"
    );
    assert!(
        collections::collections_tab(&state).unwrap().workspaces[&collection]
            .media_hydration
            .flight
            .is_none(),
        "shared presentation never starts full hydration"
    );
}

#[tokio::test]
async fn new_poster_strings_cannot_bypass_the_shared_summary_byte_bound() {
    let mut state = fixture(12).await;
    capability(&mut state, true);
    let disclosed = all_libraries::applied(&state)
        .unwrap()
        .index
        .movies
        .iter()
        .map(|item| item.media_id)
        .collect::<Vec<_>>();
    for id in &disclosed {
        drop(ensure(&mut state, vec![*id]));
        let flight = cache(&state).flight.clone().unwrap();
        let mut reply = response(&flight);
        // A single response remains below the transport ceiling, but retaining
        // every permitted response would exceed 2 MiB through this new field.
        reply.wire.items[0].summary.as_mut().unwrap().theme_color =
            Some("x".repeat(200_000));
        flight.request.validate_response(&reply).unwrap();
        drop(update(&mut state, Message::Loaded(flight, Ok(reply))));
        assert!(cache(&state).bytes <= MAX_BYTES);
        assert!(cache(&state).entries.len() <= MAX_ENTRIES);
    }
    assert!(
        cache(&state).entries.len() < disclosed.len(),
        "byte pressure must evict before reaching the entry limit"
    );
    assert!(state.media_repo.read().is_none());
}
fn home_response(
    stamp: &AllLibraryIndexStamp,
    library: LibraryId,
    ids: &[MediaID],
    start: usize,
    theme_bytes: usize,
) -> ferrex_player_api::home_rows::HomeRowsResponse {
    use ferrex_core::api::types::home_rows::*;
    let members = ids
        .iter()
        .skip(start)
        .take(if theme_bytes == 0 { 50 } else { 3 })
        .enumerate()
        .map(|(offset, id)| HomeRowMember {
            media_id: *id,
            library_id: library,
            summary: (theme_bytes != 0 || (start + offset) % 17 != 0).then(
                || MediaCardSummary {
                    title: format!("Home {id}"),
                    year: None,
                    synopsis: None,
                    poster_iid: None,
                    backdrop_iid: None,
                    theme_color: (theme_bytes != 0)
                        .then(|| "x".repeat(theme_bytes)),
                    available_seasons: None,
                    number_of_seasons: None,
                },
            ),
            watch: None,
            playback: None,
        })
        .collect();
    let response = ferrex_player_api::home_rows::HomeRowsResponse {
        session_fence: None,
        wire: ReadHomeRowsResponse {
            schema_version: HOME_ROWS_VERSION,
            request_id: Uuid::new_v4(),
            stamp: stamp.clone(),
            windows: vec![HomeRowWindowResponse {
                row_key: HomeRowKey::Library {
                    library_id: library,
                    media_kind: HomeLibraryMediaKind::Movie,
                },
                normalized_query: None,
                query_hash: "home-capacity-fixture".into(),
                ordering_profile: HomeRowOrderingProfile::LibraryQuery,
                order_revision: HOME_ROWS_ORDER_REVISION,
                total: Some(ids.len() as u32),
                start: start as u32,
                state: HomeRowWindowState::Ready,
                members,
                error: None,
            }],
        },
    };
    assert!(
        serde_json::to_vec(&response.wire).unwrap().len()
            <= HOME_ROWS_MAX_RESPONSE_BYTES
    );
    response
}

#[tokio::test]
async fn home_capacity_protects_more_than_256_typed_and_negative_summaries_then_contracts()
 {
    let mut state = fixture(340).await;
    let applied = all_libraries::applied(&state).unwrap();
    let stamp = applied.stamp.clone();
    let library =
        state.content_access.as_ref().unwrap().permitted_library_ids[0];
    let ids = applied
        .index
        .movies
        .iter()
        .map(|m| m.media_id)
        .filter(|id| matches!(id, MediaID::Movie(_)))
        .take(320)
        .collect::<Vec<_>>();
    assert_eq!(ids.len(), 320);
    state.domains.ui.state.scope = Scope::Home;
    state
        .domains
        .ui
        .state
        .home_rows
        .rows
        .bind(Uuid::new_v4(), state.content_access.clone().unwrap());
    let protected = ids.iter().copied().collect::<HashSet<_>>();
    protect_home(&mut state, &protected);
    for start in (0..ids.len()).step_by(50) {
        let response = home_response(&stamp, library, &ids, start, 0);
        assert!(home_fits(&state, &response, &protected));
        install_home(&mut state, &response, &protected);
    }
    assert_eq!(cache(&state).entries.len(), 320);
    assert!(cache(&state).bytes <= MAX_BYTES);
    assert!(
        ids.iter()
            .all(|id| has_presentation(&state, *id, library, &stamp))
    );
    assert!(cache(&state).entries[&ids[0]].card.summary.is_none());
    let keep = ids.iter().take(20).copied().collect::<HashSet<_>>();
    protect_home(&mut state, &keep);
    assert!(cache(&state).entries.len() <= 20 + MAX_ENTRIES);
    assert!(keep.iter().all(|id| cache(&state).entries.contains_key(id)));
    let capacity = cache(&state).entries.capacity();
    protect_home(&mut state, &keep);
    assert_eq!(
        cache(&state).entries.capacity(),
        capacity,
        "unchanged demand does not shrink every frame"
    );
    release_home(&mut state);
    assert!(cache(&state).entries.len() <= MAX_ENTRIES);
    assert!(cache(&state).home_protection.is_none());
}

#[tokio::test]
async fn home_capacity_byte_refusal_preserves_prior_entries_atomically() {
    let mut state = fixture(40).await;
    let applied = all_libraries::applied(&state).unwrap();
    let stamp = applied.stamp.clone();
    let library =
        state.content_access.as_ref().unwrap().permitted_library_ids[0];
    let ids = applied
        .index
        .movies
        .iter()
        .map(|m| m.media_id)
        .filter(|id| matches!(id, MediaID::Movie(_)))
        .collect::<Vec<_>>();
    state.domains.ui.state.scope = Scope::Home;
    state
        .domains
        .ui
        .state
        .home_rows
        .rows
        .bind(Uuid::new_v4(), state.content_access.clone().unwrap());
    let protected = ids.iter().copied().collect::<HashSet<_>>();
    protect_home(&mut state, &protected);
    for start in (0..24).step_by(3) {
        let response = home_response(&stamp, library, &ids, start, 80_000);
        assert!(home_fits(&state, &response, &protected));
        install_home(&mut state, &response, &protected);
    }
    assert_eq!(cache(&state).entries.len(), 24);
    let bytes = cache(&state).bytes;
    let prior = cache(&state)
        .entries
        .iter()
        .map(|(id, e)| (*id, e.card.clone()))
        .collect::<HashMap<_, _>>();
    let response = home_response(&stamp, library, &ids, 24, 80_000);
    for _ in 0..16 {
        assert!(!home_fits(&state, &response, &protected));
    }
    assert_eq!(cache(&state).bytes, bytes);
    assert!(bytes <= MAX_BYTES);
    assert_eq!(cache(&state).entries.len(), prior.len());
    assert!(
        prior
            .iter()
            .all(|(id, card)| cache(&state).entries[id].card == *card)
    );
    assert!(
        ids.iter()
            .skip(24)
            .all(|id| !cache(&state).entries.contains_key(id))
    );
}
