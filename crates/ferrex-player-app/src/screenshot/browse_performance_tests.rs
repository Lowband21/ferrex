//! CPU construction/layout profile over authorized archived catalogue fixtures.
//! No network, screenshot/GPU throughput, or physical input latency claims.
use super::*;
use ferrex_core::player_prelude::{
    Media, MediaID, MediaIDLike, MovieBatchId, MovieID,
    MovieReferenceBatchResponse, SeriesBundleResponse, SeriesID,
};
use ferrex_player_repository::{CatalogueOrigin, CatalogueReceipt, MediaRepo};
use ferrex_player_ui::domains::ui::{
    shell_ui::Scope, types::ViewState, views::library,
};
use iced::advanced::renderer::Headless;
use iced_test::runtime::{UserInterface, user_interface};
use serde_json::json;

pub(super) fn fixture(count: usize) -> State {
    fixture_counts(count * 4 / 5, count - count * 4 / 5)
}

pub(super) fn fixture_counts(movie_count: usize, series_count: usize) -> State {
    let count = movie_count + series_count;
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state =
        PlayerScenario::DesktopCollectionsManualEditor.build(&config);
    let grant = state.content_access.clone().unwrap();
    let receipts = || {
        state
            .domains
            .library
            .state
            .libraries
            .iter()
            .map(|l| {
                (
                    l.id,
                    CatalogueReceipt {
                        origin: CatalogueOrigin::Online,
                        authority: Some(grant.snapshot().clone()),
                        ..Default::default()
                    },
                )
            })
            .collect()
    };
    state
        .media_repo
        .write()
        .as_mut()
        .unwrap()
        .set_catalogue_receipts(receipts());
    let snapshot = state
        .domains
        .ui
        .state
        .repo_accessor
        .local_catalogue_snapshot(&grant, None)
        .unwrap();
    let mut movie = snapshot
        .records
        .iter()
        .find_map(|r| match &r.media {
            Media::Movie(m) => Some((**m).clone()),
            _ => None,
        })
        .unwrap();
    let mut series = snapshot
        .records
        .iter()
        .find_map(|r| match &r.media {
            Media::Series(m) => Some((**m).clone()),
            _ => None,
        })
        .unwrap();
    if std::env::var_os("FERREX_BROWSE_RICH_METADATA").is_some() {
        let overview = "A long catalogue synopsis with relationships, conflicts and descriptive locations. ".repeat(64);
        let cast: Vec<ferrex_model::details::CastMember> = (0..48).map(|i| serde_json::from_value(serde_json::json!({"id":i,"name":format!("Performer {i} with a deliberately long display name"),"character":format!("Character {i} with an equally long role description"),"order":i})).unwrap()).collect();
        let crew: Vec<ferrex_model::details::CrewMember> = (0..24).map(|i| serde_json::from_value(serde_json::json!({"id":i,"name":format!("Crew member {i} with a long display name"),"job":"Detailed production job","department":"Production department"})).unwrap()).collect();
        let keywords: Vec<_> = (0..32).map(|i| ferrex_model::details::Keyword{id:i,name:format!("Catalogue keyword {i} with additional contextual description")}).collect();
        let related: Vec<_> = (0..48)
            .map(|i| ferrex_model::details::RelatedMediaRef {
                tmdb_id: i,
                title: Some(format!(
                    "Related title {i} with its long catalogue subtitle"
                )),
            })
            .collect();
        movie.details.overview = Some(overview.clone());
        movie.details.cast = cast.clone();
        movie.details.crew = crew.clone();
        movie.details.keywords = keywords.clone();
        movie.details.recommendations = related.clone();
        movie.details.similar = related.clone();
        series.details.overview = Some(overview);
        series.details.cast = cast;
        series.details.crew = crew;
        series.details.keywords = keywords;
        series.details.recommendations = related.clone();
        series.details.similar = related;
    }
    let mut libraries = state.domains.library.state.libraries.clone();
    for lib in &mut libraries {
        lib.media = None;
    }
    let mut repo = MediaRepo::new(
        rkyv::to_bytes::<rkyv::rancor::Error>(&libraries).unwrap(),
    )
    .unwrap();
    let batch = MovieBatchId::new(1).unwrap();
    let unique_synopsis =
        std::env::var_os("FERREX_BROWSE_UNIQUE_SYNOPSIS").is_some();
    let movies = (0..movie_count)
        .map(|i| {
            let mut m = movie.clone();
            m.id = MovieID(uuid::Uuid::from_u128(100_000 + i as u128));
            m.file.media_id = MediaID::Movie(m.id);
            m.title =
                format!("Movie {:06} catalogue fixture", (i * 7919) % count)
                    .into();
            m.details.title = m.title.to_string();
            if unique_synopsis && let Some(overview) = &mut m.details.overview {
                overview.replace_range(
                    ..64,
                    &format!(
                        "{:<64}",
                        format!(
                            "Movie item {i:06}: uniquely identified synopsis."
                        )
                    ),
                );
            }
            m.batch_id = Some(batch);
            m
        })
        .collect();
    repo.install_movie_reference_batch_internal(
        movie.library_id,
        batch,
        rkyv::to_bytes::<rkyv::rancor::Error>(&MovieReferenceBatchResponse {
            library_id: movie.library_id,
            batch_id: batch,
            movies,
        })
        .unwrap(),
    )
    .unwrap();
    for i in 0..series_count {
        let mut s = series.clone();
        s.id = SeriesID(uuid::Uuid::from_u128(200_000 + i as u128));
        s.title = ferrex_model::titles::SeriesTitle::new(format!(
            "Series {:06} catalogue fixture",
            (i * 7919) % count
        ))
        .unwrap();
        s.details.name = s.title.to_string();
        if unique_synopsis && let Some(overview) = &mut s.details.overview {
            overview.replace_range(
                ..64,
                &format!(
                    "{:<64}",
                    format!(
                        "Series item {i:06}: uniquely identified synopsis."
                    )
                ),
            );
        }
        repo.install_series_bundle_internal(
            s.library_id,
            s.id,
            rkyv::to_bytes::<rkyv::rancor::Error>(&SeriesBundleResponse {
                library_id: s.library_id,
                series_id: s.id,
                series: s,
                seasons: vec![],
                episodes: vec![],
            })
            .unwrap(),
        )
        .unwrap();
    }
    repo.set_catalogue_receipts(receipts());
    *state.media_repo.write() = Some(repo);
    state.loading = false;
    state.domains.ui.state.error_message = None;
    state.domains.ui.state.scope = Scope::BrowseAll;
    state.domains.ui.state.view = ViewState::Library;
    state.domains.ui.state.library_surfaces.preferences.browse =
        ferrex_player_ui::domains::ui::views::library_surface::ViewMode::Posters;
    state
}

fn sample(
    state: &State,
    size: Size,
    cache: user_interface::Cache,
    renderer: &mut iced::Renderer,
) -> (user_interface::Cache, f64) {
    let start = Instant::now();
    let ui = UserInterface::build(
        library::view_library(state),
        size,
        cache,
        renderer,
    );
    (ui.into_cache(), start.elapsed().as_secs_f64() * 1000.0)
}

#[test]
#[ignore = "explicit CPU profile; native renderer initialization and isolated XDG required"]
fn combined_browse_catalogue_scale_profile() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let mut renderer = executor::block_on(<iced::Renderer as Headless>::new(
        iced::Font::DEFAULT,
        iced::Pixels(16.0),
        None,
    ))
    .unwrap();
    let mut results = vec![];
    for count in [1_000, 10_000, 50_000] {
        let mut state = fixture(count);
        let start = Instant::now();
        let snapshot = state
            .domains
            .ui
            .state
            .repo_accessor
            .local_catalogue_snapshot(
                state.content_access.as_ref().unwrap(),
                None,
            )
            .unwrap();
        let snapshot_ms = start.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(snapshot.records.len(), count);
        drop(snapshot);
        let start = Instant::now();
        let cards = library::catalogue_cards(&state).unwrap();
        let all_cards_ms = start.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(cards.len(), count);
        let first = cards[0].media.unwrap().media_id.to_uuid();
        // This is an explicit simulated server response, built once from the
        // declared fixture outside measured redraws. Production receives these
        // partitions through the approved server endpoint and never does this.
        use ferrex_core::api::types::catalog_indices::*;
        use ferrex_player_ui::domains::ui::library_ui::all_libraries;
        drop(crate::update::update(&mut state, DomainMessage::NoOp));
        let request = all_libraries::pending_request(&state).unwrap();
        let authority =
            ferrex_player_ui::common::messages::ContentTaskAuthority::capture(
                &state,
            )
            .unwrap();
        let grant = state.content_access.as_ref().unwrap();
        let items: Vec<_> = cards
            .iter()
            .map(|c| {
                let m = c.media.unwrap();
                CatalogIndexEntry {
                    media_id: m.media_id,
                    library_id: m.library_id,
                }
            })
            .collect();
        let movies = items
            .iter()
            .enumerate()
            .filter_map(|(i, m)| {
                matches!(m.media_id, MediaID::Movie(_)).then_some(i as u32)
            })
            .collect::<Vec<_>>();
        let series = items
            .iter()
            .enumerate()
            .filter_map(|(i, m)| {
                matches!(m.media_id, MediaID::Series(_)).then_some(i as u32)
            })
            .collect::<Vec<_>>();
        use ferrex_core::api::types::collection_authoring::{
            BrowseCollectionObservation, CollectionAuthoringAuthority,
            CollectionBrowseQuery,
        };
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
        let ids = items.iter().map(|item| item.media_id).collect::<Vec<_>>();
        let observation = BrowseCollectionObservation {
            query_hash:
                ferrex_core::application::lab_selection::canonical_hash(
                    &normalized_query,
                )
                .unwrap(),
            ordered_membership_hash:
                ferrex_core::application::lab_selection::canonical_hash(&ids)
                    .unwrap(),
            member_count: items.len(),
            authority: CollectionAuthoringAuthority {
                server_id: grant.server_id,
                policy_revision: grant.policy_revision,
                corpus_revision: grant.corpus_revision,
            },
        };
        let response = AllLibraryIndicesResponse {
            sort_groups: vec![],
            schema_version: 1,
            request_id: request,
            stamp: AllLibraryIndexStamp {
                account_id: authority.account_id,
                server_id: grant.server_id,
                policy_revision: grant.policy_revision,
                corpus_revision: grant.corpus_revision,
                catalog_sequence: 1,
                watch_sequence: 1,
            },
            counts: CatalogPartitionCounts {
                movies: CatalogPartitionCount {
                    total: movies.len(),
                    matched: movies.len(),
                },
                series: CatalogPartitionCount {
                    total: series.len(),
                    matched: series.len(),
                },
            },
            items,
            movies,
            series,
            complete: true,
            normalized_query: Some(normalized_query),
            observation: Some(observation),
        };
        let response_json_bytes = serde_json::to_vec(&response).unwrap().len();
        let start = Instant::now();
        drop(all_libraries::loaded(
            &mut state,
            request,
            authority,
            Ok(response),
        ));
        let index_install_ms = start.elapsed().as_secs_f64() * 1000.0;
        assert!(all_libraries::applied(&state).is_some());
        drop(cards);
        let (mut cache, cold_ms) = sample(
            &state,
            Size::new(1440.0, 900.0),
            user_interface::Cache::default(),
            &mut renderer,
        );
        let mut timings = vec![];
        for i in 0..8 {
            // A hover/animation redraw must rebuild the responsive child even
            // without scrolling. Alternate hover and viewport sizes; retain the
            // real native widget cache exactly as the runtime does.
            state.domains.ui.state.hovered_media_id = (i % 2 == 0).then(|| {
                ferrex_player_ui::infra::shader_widgets::poster::PosterInstanceKey::new(
                    first, None,
                )
            });
            drop(crate::update::update(
                &mut state,
                DomainMessage::Ui(
                    ferrex_player_ui::domains::ui::messages::UiMessage::FrameTick(
                        Instant::now(),
                    ),
                ),
            ));
            let (next, ms) = sample(
                &state,
                Size::new(if i % 2 == 0 { 1440.0 } else { 1400.0 }, 900.0),
                cache,
                &mut renderer,
            );
            cache = next;
            timings.push(ms);
        }
        let id =
            ferrex_player_ui::domains::ui::views::library_surface::SurfaceId::BrowseAll;
        let mut scroll = vec![];
        for offset in [2500.0, 5000.0, 0.0] {
            state
                .domains
                .ui
                .state
                .library_surfaces
                .surface_mut(id)
                .scroll_y = offset;
            let (next, ms) =
                sample(&state, Size::new(1440.0, 900.0), cache, &mut renderer);
            cache = next;
            scroll.push(ms);
        }
        results.push(json!({"titles":count,"server_index_install_ms":index_install_ms,"server_response_json_bytes":response_json_bytes,"authorized_snapshot_ms":snapshot_ms,"legacy_all_cards_ms":all_cards_ms,"first_view_layout_ms":cold_ms,"hover_frame_resize_redraw_ms":timings,"retained_scroll_view_layout_ms":scroll}));
    }
    let report = json!({"source_revision":std::env::var("FERREX_NATIVE_SOURCE_REVISION").unwrap_or_default(),"build_profile":"cargo test debug", "measures":"CPU production Browse view construction + native responsive layout; excludes draw/GPU presentation", "fixtures":"80% movie batch / 20% series bundle; authorized receipts; mixed title sort order; no requests to a real server", "results":results});
    println!("BROWSE_PROFILE {report}");
    if let Some(path) = std::env::var_os("FERREX_BROWSE_PROFILE_JSON") {
        fs::write(path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }
}
