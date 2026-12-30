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
    state.content_access =
        Some(ferrex_player_api::testing::stubs::api::access_receipt(
            ContentAccessSnapshot {
                account_id: user.id,
                server_id: Uuid::from_u128(2),
                policy_revision: 3,
                corpus_revision: 4,
                permitted_library_ids: vec![LibraryId(Uuid::from_u128(5))],
                verified_at: now,
                expires_at: now + chrono::Duration::hours(1),
            },
        ));
    crate::connection::testing::bind(&mut state);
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
            sort_groups: vec![],
            sort_values: vec![],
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
    let request = pending_capabilities(state).unwrap();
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
                        facts: Default::default(),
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
    let request = pending_capabilities(&state).unwrap();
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
    ferrex_player_api::testing::stubs::api::edit_receipt(
        state.content_access.as_mut().unwrap(),
        |a| a.policy_revision += 1,
    );
    crate::connection::testing::bind(&mut state);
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
    for mode in [
        super::super::ViewMode::Wide,
        super::super::ViewMode::Posters,
    ] {
        scroll_index(mode).await;
    }
}

async fn scroll_index(mode: super::super::ViewMode) {
    let mut state = fixture(400).await;
    capability(&mut state, true);
    super::super::retained_mut(&mut state).preferences.browse = mode;
    let geometry = super::super::super::library::geometry(
        &state,
        mode,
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
async fn only_the_current_window_can_preload_after_a_distant_poster_jump() {
    use super::super::ViewMode;
    use ferrex_core::player_prelude::{ImageRequest, ImageSize, Priority};
    let mut state = fixture(400).await;
    capability(&mut state, true);
    state.interface_mode = crate::state::InterfaceMode::Desktop;
    super::super::retained_mut(&mut state).preferences.browse =
        ViewMode::Posters;
    let geometry = super::super::super::library::geometry(
        &state,
        ViewMode::Posters,
        state.window_size.width,
    );
    let surface = super::super::retained_mut(&mut state)
        .surface_mut(SurfaceId::BrowseAll);
    surface.viewport_height = geometry.row_height * 2.;
    drop(ensure_browse(&mut state));
    let flight = cache(&state).flight.clone().unwrap();
    let late = response(&flight);
    super::super::retained_mut(&mut state)
        .surface_mut(SurfaceId::BrowseAll)
        .scroll_y = 20. * geometry.row_height
        + super::super::SurfaceGeometry::SECTION_HEIGHT;
    drop(update(&mut state, Message::Loaded(flight, Ok(late))));
    assert_eq!(state.image_service.queue_len(), 0);
    drop(ensure_browse(&mut state));
    let fresh = cache(&state).flight.clone().unwrap();
    let mut reply = response(&fresh);
    let size = ImageSize::Poster(
        state.domains.settings.display.library_poster_quality,
    );
    let mut expected = HashSet::new();
    for card in &mut reply.wire.items {
        let iid = Uuid::new_v4();
        card.summary.as_mut().unwrap().poster_iid = Some(iid);
        expected.insert(ImageRequest::new(iid, size));
    }
    drop(update(&mut state, Message::Loaded(fresh, Ok(reply))));
    assert!(expected.len() > geometry.columns);
    let next = state.image_service.get_next_request().unwrap();
    assert_eq!(next.priority, Priority::Visible);
    assert!(expected.remove(&next));
    assert_eq!(state.image_service.snapshot_state().queued, expected);
    // Jump to an empty window while every poster from the last one is
    // still queued. A late title reply must leave the new window alone.
    super::super::retained_mut(&mut state)
        .surface_mut(SurfaceId::BrowseAll)
        .scroll_y = 40. * geometry.row_height;
    drop(ensure_browse(&mut state));
    assert_eq!(state.image_service.queue_len(), 0);
    // Back into the previous window needs no new summary admission.
    super::super::retained_mut(&mut state)
        .surface_mut(SurfaceId::BrowseAll)
        .scroll_y = 20. * geometry.row_height
        + super::super::SurfaceGeometry::SECTION_HEIGHT;
    drop(ensure_browse(&mut state));
    expected.insert(next);
    assert_eq!(state.image_service.snapshot_state().queued, expected);
    state.domains.ui.state.scope = Scope::Home;
    drop(ensure_browse(&mut state));
    assert_eq!(state.image_service.queue_len(), 0);
}

#[tokio::test]
async fn an_arrow_key_moves_the_titles_on_the_page_by_a_row() {
    use super::super::{ViewMode, retained, retained_mut};
    use crate::domains::ui::{
        motion_controller::{Direction, MotionMessage, update::update as key},
        playback_ui::origin_tests::scrolls_by_id,
        views::{browse_controls::Menu, library},
    };
    use std::time::{Duration, Instant};
    let mut state = fixture(400).await;
    capability(&mut state, true);
    let id = LibraryId(Uuid::from_u128(5));
    let index = retained(&state).browse_all.applied.clone().unwrap();
    retained_mut(&mut state).scoped_indices.insert(id, index);
    state
        .tab_manager
        .register_library(id, ferrex_model::LibraryType::Movies);
    assert!(state.tab_manager.set_active_tab(TabId::Library(id)));
    state.domains.ui.state.scope = Scope::Library(id);
    let surface = SurfaceId::Library(id);
    for mode in [ViewMode::Posters, ViewMode::Wide] {
        let surfaces = retained_mut(&mut state);
        surfaces.preferences.set(surface, mode);
        let list = [surfaces.surface_mut(surface).scroll_id.clone()];
        let width = state.window_size.width;
        let row = library::geometry(&state, mode, width).row_height;
        drop(key(&mut state, MotionMessage::Start(Direction::Down)));
        drop(key(&mut state, MotionMessage::Stop(Direction::Down)));
        let now = Instant::now();
        drop(key(&mut state, MotionMessage::Tick(now)));
        let later = MotionMessage::Tick(now + Duration::from_secs(1));
        let task = key(&mut state, later).map(DomainMessage::Ui);
        let scrolls = scrolls_by_id(task, &list).await;
        assert_eq!(scrolls[0].last().unwrap().y, Some(row));
        assert!(!state.domains.ui.state.motion_controller.is_active());
    }
    // A menu has the keys for itself, and ends what they had started.
    drop(key(&mut state, MotionMessage::Start(Direction::Down)));
    retained_mut(&mut state).browse_controls.menu = Some(Menu::Sort);
    drop(key(&mut state, MotionMessage::Tick(Instant::now())));
    assert!(!state.domains.ui.state.motion_controller.is_active());
    drop(key(&mut state, MotionMessage::Start(Direction::Down)));
    assert!(!state.domains.ui.state.motion_controller.is_active());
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
        Message::Loaded(flight, Err(CardReadError::Unavailable)),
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
    let request = pending_capabilities(&state).unwrap();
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
            Err(CardReadError::Unavailable),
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
                        facts: Default::default(),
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

    // A tall display can show more than a server batch. Repeated occurrences
    // must consume neither the miss budget nor every owner slot.
    let tab = collections::collections_tab_mut(&mut state);
    let workspace = tab.workspaces.get_mut(&collection).unwrap();
    let members = &mut workspace.published.as_mut().unwrap().members;
    let repeated = members[MEDIA_CARDS_LIMIT].media_id;
    for member in &mut members[..MEDIA_CARDS_LIMIT] {
        member.media_id = repeated;
    }
    workspace.source_changed();
    super::super::retained_mut(&mut state)
        .surface_mut(SurfaceId::Collection(collection))
        .viewport_height = 40000.;
    drop(collections::presentation_changed(&mut state));
    let batch = &cache(&state)
        .flight
        .as_ref()
        .expect("next distinct cards")
        .request
        .wire
        .media_ids;
    assert_eq!(batch.len(), MEDIA_CARDS_LIMIT);
    assert_eq!(batch[0], repeated);
    assert_eq!(
        batch.iter().collect::<HashSet<_>>().len(),
        MEDIA_CARDS_LIMIT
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
