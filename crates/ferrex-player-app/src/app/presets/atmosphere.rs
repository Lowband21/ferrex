//! Local curated cinema assets injected into the production image service.
use super::*;
use ferrex_player_ui::infra::{
    design_preview::atmosphere::{self, Session, Work},
    preset_stubs::TestApiService,
};
fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../design/assets/curated-cinema-001")
}
pub(crate) fn session() -> Session {
    let root = root();
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("manifest.json"))
            .expect("curated artwork manifest"),
    )
    .expect("curated artwork JSON");
    let works = manifest["items"]
        .as_array()
        .expect("curated items")
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let format = item["format"].as_str().unwrap_or("movie").to_string();
            let load = |role: &str| -> Option<Handle> {
                let path = item[role]
                    .get("path")
                    .and_then(|p| p.as_str())
                    .or_else(|| item[role].as_str())?;
                let bytes = std::fs::read(root.join(path))
                    .unwrap_or_else(|e| panic!("curated {role} {path}: {e}"));
                Some(
                    atmosphere::fixture_image(
                        &bytes,
                        if role == "poster" { 512 } else { 1280 },
                    )
                    .expect("curated image decoding"),
                )
            };
            Work {
                id: atmosphere::media_id(i, format == "series"),
                source_id: item["id"].as_str().unwrap().into(),
                title: item["title"].as_str().unwrap().into(),
                year: item["year"].as_i64().unwrap_or(0) as i32,
                format,
                overview: item["synopsis"].as_str().unwrap_or("").into(),
                genres: item["genres"]
                    .as_array()
                    .map(|g| {
                        g.iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default(),
                runtime_minutes: item["runtime_minutes"]
                    .as_u64()
                    .map(|n| n as u32),
                poster: load("poster").expect("curated poster path"),
                backdrop: load("backdrop"),
            }
        })
        .collect::<Vec<_>>();
    assert!(works.len() >= 7, "atmosphere preview requires seven works");
    let material_root = root.parent().unwrap().join("atmosphere-001");
    let materials = ["teal.png", "plum.png", "copper.png"]
        .into_iter()
        .map(|name| {
            let bytes = std::fs::read(material_root.join(name))
                .unwrap_or_else(|e| panic!("authored atmosphere {name}: {e}"));
            atmosphere::fixture_image(&bytes, 1536)
                .expect("authored material decoding")
        })
        .collect();
    Session {
        saved: vec![
            works[8.min(works.len() - 1)].id,
            works[9.min(works.len() - 1)].id,
        ],
        works,
        exploring: false,
        direction: 0,
        notice: None,
        scroll_y: 0.0,
        expanded_region: None,
        overview_offsets: [0.0; 3],
        expanded_offsets: [0.0; 3],
        materials,
    }
}
pub(crate) fn collection_id() -> CollectionId {
    CollectionId(Uuid::from_u128(0x61746d6f_636f_7000_8000_000000000001))
}
pub(crate) fn state(config: &AppConfig) -> State {
    build(config, None)
}
pub(super) fn build(
    config: &AppConfig,
    collection: Option<PlayerScenario>,
) -> State {
    let mut isolated = config.clone().with_test_stubs(true);
    isolated.server_url = Arc::from("http://127.0.0.1:9");
    let mut state = authenticated_base_state(&isolated, false);
    let catalog = session();
    let movies_library = seeded_library(
        seed_library_id(0),
        "Curated cinema",
        LibraryType::Movies,
        "/isolated-atmosphere/movies",
    );
    let series_library = seeded_library(
        seed_library_id(1),
        "Curated series",
        LibraryType::Series,
        "/isolated-atmosphere/series",
    );
    let mut movies = vec![];
    let mut series = vec![];
    for (index, work) in catalog.works.iter().enumerate() {
        let date = work.year.to_string();
        let poster = atmosphere::artwork_id(index, false);
        let backdrop = work
            .backdrop
            .as_ref()
            .map(|_| atmosphere::artwork_id(index, true));
        let genres = work
            .genres
            .iter()
            .enumerate()
            .map(|(i, name)| GenreInfo {
                id: i as u64 + 1,
                name: name.clone(),
            })
            .collect();
        match work.id {
            MediaID::Movie(id) => {
                let mut m = seeded_movie(
                    index,
                    movies_library.id,
                    &work.title,
                    &work.overview,
                    &date,
                    work.runtime_minutes.unwrap_or(0),
                    0.0,
                    "#40676c",
                );
                m.id = id;
                m.file.media_id = work.id;
                m.file.media_file_metadata = None;
                m.details.primary_poster_iid = Some(poster);
                m.details.primary_backdrop_iid = backdrop;
                m.details.runtime = work.runtime_minutes;
                m.details.vote_average = None;
                m.details.vote_count = None;
                m.details.popularity = None;
                m.details.content_rating = None;
                m.details.genres = genres;
                m.details.cast.clear();
                m.details.crew.clear();
                m.details.tagline = None;
                m.details.backdrop_path = None;
                m.details.poster_path = None;
                m.endpoint =
                    MovieURL::from(format!("/isolated-atmosphere/movie/{id}"));
                movies.push(m);
            }
            MediaID::Series(id) => {
                let mut s = seeded_series(
                    index,
                    series_library.id,
                    &work.title,
                    &work.overview,
                    &date,
                    0,
                    0,
                    0.0,
                    "#7b536f",
                );
                s.id = id;
                s.details.primary_poster_iid = Some(poster);
                s.details.primary_backdrop_iid = backdrop;
                s.details.vote_average = None;
                s.details.vote_count = None;
                s.details.popularity = None;
                s.details.genres = genres;
                s.details.backdrop_path = None;
                series.push(s);
            }
            _ => unreachable!(),
        }
    }
    let seed = seed_library_state_from(
        &mut state,
        SeededLibraryState {
            movies_library,
            series_library,
            movies,
            series,
            seasons: vec![],
            episodes: vec![],
        },
    );
    for (i, work) in catalog.works.iter().enumerate() {
        for size in [
            state.domains.settings.display.library_poster_quality,
            state.domains.settings.display.detail_poster_quality,
            PosterSize::W342,
        ] {
            state.image_service.mark_loaded(
                &ImageRequest::new(
                    atmosphere::artwork_id(i, false),
                    ImageSize::Poster(size),
                )
                .with_priority(Priority::Visible),
                work.poster.clone(),
                0,
            );
        }
        if let Some(handle) = &work.backdrop {
            for size in [BackdropSize::W780, BackdropSize::W1280] {
                state.image_service.mark_loaded(
                    &ImageRequest::new(
                        atmosphere::artwork_id(i, true),
                        ImageSize::Backdrop(size),
                    )
                    .with_priority(Priority::Visible),
                    handle.clone(),
                    0,
                );
            }
        }
    }
    state.domains.ui.state.view = ViewState::Library;
    state.domains.ui.state.scope = Scope::Home;
    state.tab_manager.set_active_tab(TabId::Home);
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let id = collection_id();
    let now = fixed_time(0);
    let members = catalog
        .saved
        .iter()
        .enumerate()
        .map(|(i, id)| {
            CollectionMember::new(
                *id,
                catalog
                    .works
                    .iter()
                    .find(|w| w.id == *id)
                    .unwrap()
                    .title
                    .clone(),
                i as u32,
            )
        })
        .collect::<Vec<_>>();
    let summary = CollectionSummary {
        identity: CollectionIdentity::for_id(id),
        title: "After the credits".into(),
        description: None,
        kind: CollectionKind::Manual,
        source: CollectionSource::Manual,
        // Somebody can only save into their own.
        owner: CollectionOwner {
            owner_type: CollectionOwnerType::User,
            user_id: Some(seed_user_id(0)),
            ..Default::default()
        },
        scope: CollectionScope::User,
        visibility: CollectionVisibility::Shared,
        presentation: CollectionPresentationMode::Grid,
        media_scope: CollectionMediaScope::Types {
            media_types: vec![
                CollectionMediaKind::Movie,
                CollectionMediaKind::Series,
            ],
        },
        duplicate_policy: CollectionDuplicatePolicy::DeduplicateMedia,
        artwork: Default::default(),
        theme: Default::default(),
        provenance: Default::default(),
        version: CollectionVersion {
            revision: 1,
            ..Default::default()
        },
        timestamps: CollectionTimestamps {
            created_at: now,
            updated_at: now,
            archived_at: None,
        },
        item_count: members.len() as u32,
        materialization: CollectionMaterializationStatus {
            state: CollectionMaterializationState::Ready,
            item_count: members.len() as u32,
            ..Default::default()
        },
    };
    api.upsert_collection(
        CollectionDetail {
            summary: summary.clone(),
            rule: None,
            items_preview: members.clone(),
            shelf_placements: vec![],
        },
        members,
    );
    home_rows::install_with_api(&mut state, &seed, api.clone());
    if let Some(scenario) = collection {
        // Let the stub answer the same capability check as a connected library.
        let grant = state.content_access.as_ref().expect("fixture authority");
        api.set_home_rows_fixture(
            ferrex_player_api::testing::stubs::api::HomeRowsFixture {
                stamp: catalog_indices::for_seed(grant, &seed).stamp,
                rows: Vec::new(),
            },
        );
        showcase::collections(&mut state, &catalog, summary, &api, scenario);
    }
    state
}
