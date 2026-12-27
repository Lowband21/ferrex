//! Hash-bound real metadata/artwork, mapped to deliberately synthetic fixture IDs.
use super::*;
use ferrex_player_ui::infra::{
    design_preview::pair::{Connection, Session, Work},
    preset_stubs::TestApiService,
};

const SOURCE: &str =
    include_str!("../../../../../design/fixtures/pair-agency-001.json");
const PACKET: &str =
    "6bb8c7cb51673ad1fe6aa72502e2d91ff21e04594944a51fcd084d0f8eb9d86b";
pub(crate) fn media_id(reference: &str) -> MediaID {
    let (kind, n) = reference.split_once('-').expect("fixture reference");
    let number = n.parse::<u128>().expect("fixture ordinal");
    let id = Uuid::from_u128(
        0x70616972_7374_7000_8000_000000000000
            + number
            + if kind == "movie" { 0 } else { 0x100 },
    );
    if kind == "movie" {
        MediaID::Movie(MovieID(id))
    } else {
        MediaID::Series(SeriesID(id))
    }
}
pub(crate) fn session() -> Session {
    let value: serde_json::Value =
        serde_json::from_str(SOURCE).expect("pair fixture JSON");
    assert_eq!(value["packet"]["sha256"], PACKET);
    let works = value["media"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(reference, m)| Work {
            id: media_id(reference),
            study_ref: reference.clone(),
            title: m["title"].as_str().unwrap().into(),
            overview: m["overview"].as_str().unwrap().into(),
            year: m["year"].as_i64().unwrap() as i32,
            genres: m["genres"]
                .as_array()
                .unwrap()
                .iter()
                .map(|g| g.as_str().unwrap().into())
                .collect(),
            runtime_minutes: m["runtime_minutes"].as_u64().map(|n| n as u32),
        })
        .collect();
    let connections = ["initial", "left", "right", "different"]
        .into_iter()
        .map(|key| {
            let r = &value["relationships"][key];
            Connection {
                id: r["id"].as_str().unwrap().into(),
                pair: [
                    media_id(r["pair"][0].as_str().unwrap()),
                    media_id(r["pair"][1].as_str().unwrap()),
                ],
                heading: r["heading"].as_str().unwrap().into(),
                premise: r["premise"].as_str().unwrap().into(),
            }
        })
        .collect();
    Session::new(works, connections, PACKET.into())
}
pub(crate) fn collection_id() -> CollectionId {
    CollectionId(Uuid::from_u128(0x70616972_636f_7000_8000_000000000001))
}
pub(crate) fn state(config: &AppConfig) -> State {
    fixture(config).0
}
pub(crate) fn fixture(config: &AppConfig) -> (State, Arc<TestApiService>) {
    let mut isolated = config.clone().with_test_stubs(true);
    isolated.server_url = Arc::from("http://127.0.0.1:9");
    let mut state = authenticated_base_state(&isolated, false);
    let catalog = session();
    let movies_library = seeded_library(
        seed_library_id(0),
        "Pair preview · Movies",
        LibraryType::Movies,
        "/isolated-pair/movies",
    );
    let series_library = seeded_library(
        seed_library_id(1),
        "Pair preview · Series",
        LibraryType::Series,
        "/isolated-pair/series",
    );
    let mut movies = vec![];
    let mut series = vec![];
    let mut seasons = vec![];
    let mut episodes = vec![];
    for (index, work) in catalog.works.iter().enumerate() {
        let date = format!("{}-01-01", work.year);
        let poster = Uuid::from_u128(
            0x70616972_6172_7000_8000_000000000000 + index as u128,
        );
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
                    "#527C86",
                );
                m.id = id;
                m.file.media_id = work.id;
                m.details.primary_poster_iid = Some(poster);
                m.details.primary_backdrop_iid = None;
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
                m.endpoint =
                    MovieURL::from(format!("/isolated-pair/movie/{id}"));
                movies.push(m);
            }
            MediaID::Series(id) => {
                let mut s = seeded_series(
                    index,
                    series_library.id,
                    &work.title,
                    &work.overview,
                    &date,
                    1,
                    1,
                    0.0,
                    "#7E7855",
                );
                s.id = id;
                s.details.primary_poster_iid = Some(poster);
                s.details.primary_backdrop_iid = None;
                s.details.backdrop_path = None;
                s.details.vote_average = None;
                s.details.vote_count = None;
                s.details.popularity = None;
                s.details.content_rating = None;
                s.details.genres = genres;
                s.details.tagline = None;
                s.details.last_air_date = None;
                s.details.status = None;
                s.details.in_production = None;
                // Child rows test real navigation only. Labels explicitly disclose authored fixture content.
                let mut season = seeded_season(
                    index,
                    series_library.id,
                    id,
                    s.tmdb_id,
                    1,
                    1,
                    "Navigation fixture; no episode metadata was supplied in the selected packet.",
                    &date,
                    "#7E7855",
                );
                season.details.name = "Preview season".into();
                season.details.primary_poster_iid = Some(poster);
                season.details.runtime = None;
                season.details.air_date = None;
                let mut episode = seeded_episode(
                    index,
                    series_library.id,
                    id,
                    season.id,
                    s.tmdb_id,
                    1,
                    1,
                );
                episode.details.name = "Preview episode".into();
                episode.details.overview = Some(
                    "Authored navigation fixture. No episode plot is asserted."
                        .into(),
                );
                episode.details.runtime = None;
                episode.details.vote_average = None;
                episode.details.vote_count = None;
                episode.details.air_date = None;
                episode.details.production_code = None;
                episode.details.primary_still_iid = None;
                episode.details.still_path = None;
                seasons.push(season);
                episodes.push(episode);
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
            seasons,
            episodes,
        },
    );
    // Never substitute unrelated synthetic artwork for this explicitly requested visual fixture.
    load_artwork(&state, &catalog)
        .expect("pair preview requires its existing cached poster files");
    state.domains.ui.state.view = ViewState::Library;
    state.domains.ui.state.scope = Scope::Home;
    state.tab_manager.set_active_tab(TabId::Home);
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let id = collection_id();
    let now = fixed_time(0);
    let members = ["series-03", "movie-02"]
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let media = media_id(r);
            CollectionMember::new(
                media,
                catalog.work(media).unwrap().title.clone(),
                i as u32,
            )
        })
        .collect::<Vec<_>>();
    let summary = CollectionSummary {
        identity: CollectionIdentity::for_id(id),
        title: "Strange company".into(),
        description: None,
        kind: CollectionKind::Manual,
        source: CollectionSource::Manual,
        owner: Default::default(),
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
            summary,
            rule: None,
            items_preview: members.clone(),
            shelf_placements: vec![],
        },
        members,
    );
    state.api_service = api.clone();
    let _ = seed;
    (state, api)
}
fn load_artwork(state: &State, catalog: &Session) -> Result<(), String> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/design-study");
    let source: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("library.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    for (index, work) in catalog.works.iter().enumerate() {
        let rows = source[if matches!(work.id, MediaID::Movie(_)) {
            "movies"
        } else {
            "series"
        }]
        .as_array()
        .ok_or("Missing art source rows")?;
        let row = rows
            .iter()
            .find(|r| r["title"] == work.title)
            .ok_or("Missing artwork mapping")?;
        let iid = row["primary_poster_iid"]
            .as_str()
            .ok_or("Missing poster ID")?;
        let bytes =
            std::fs::read(root.join("posters").join(format!("{iid}.jpg")))
                .map_err(|e| format!("{}: {e}", work.title))?;
        let synthetic = Uuid::from_u128(
            0x70616972_6172_7000_8000_000000000000 + index as u128,
        );
        for size in [
            state.domains.settings.display.library_poster_quality,
            state.domains.settings.display.detail_poster_quality,
            PosterSize::W342,
        ] {
            state.image_service.mark_loaded(
                &ImageRequest::new(synthetic, ImageSize::Poster(size))
                    .with_priority(Priority::Visible),
                Handle::from_bytes(bytes.clone()),
                bytes.len() as u64,
            );
        }
    }
    Ok(())
}
