//! Real local HTTP request accounting for cold native reducers; no live service.
use super::*;
use crate::domains::ui::{
    library_ui::{self, browse_actions, scoped_indices},
    messages::UiMessage,
    shell_ui::Scope,
    tabs::{TabId, TabState},
    types::ViewState,
    views::library_surface::{
        self, ViewMode, card_summaries, catalogue_bootstrap,
    },
};
use ferrex_core::{
    api::types::{
        ApiResponse,
        library::{
            MovieReferenceBatchBlob, MovieReferenceBatchBundleResponse,
            MovieReferenceBatchResponse, SeriesBundleBlob,
            SeriesBundleBundleResponse,
        },
        media_cards::*,
        media_references::*,
    },
    domain::content_access::ContentAccessSnapshot,
    player_prelude::{
        AuthToken, EpisodeID, EpisodeReference, Library, LibraryType, Media,
        MediaIDLike, MediaOps, MovieBatchId, SeasonID, SeasonReference, Series,
        SeriesBundleResponse, SeriesID,
    },
};
use ferrex_model::{
    LibraryLikeMut,
    numbers::{EpisodeNumber, SeasonNumber},
};
use ferrex_player_api::{
    ApiClient,
    adapters::api_client_adapter::ApiClientAdapter,
    services::api::ApiService,
    testing::{TestApiService, media_fixtures::movie_reference},
};
use ferrex_player_auth::{AuthenticationFlow, types::AuthenticationMode};
use futures::StreamExt;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering},
    },
};

fn owner(media: &Media) -> ferrex_core::player_prelude::LibraryId {
    match media {
        Media::Movie(m) => m.library_id,
        Media::Series(s) => s.library_id,
        _ => unreachable!(),
    }
}
fn series(
    library_id: ferrex_core::player_prelude::LibraryId,
    index: u64,
) -> Series {
    let title = format!("Series {index:03}");
    let details = serde_json::from_value(serde_json::json!({"id":index,"name":title,"external_ids":{},"images":ferrex_model::image::MediaImages::default(),"cast":[],"crew":[],"available_episodes":1})).unwrap();
    Series {
        id: SeriesID(Uuid::from_u128(10_000 + index as u128)),
        library_id,
        tmdb_id: index,
        title: title.into(),
        details,
        endpoint: ferrex_model::urls::SeriesURL::from(
            "/series/fixture".to_string(),
        ),
        discovered_at: chrono::Utc::now(),
        created_at: chrono::Utc::now(),
        theme_color: None,
    }
}
fn series_bundle(series: &Series) -> SeriesBundleResponse {
    let library_id = series.library_id;
    let season_id = SeasonID(Uuid::from_u128(200_000 + series.tmdb_id as u128));
    let episode_id =
        EpisodeID(Uuid::from_u128(300_000 + series.tmdb_id as u128));
    let now = chrono::Utc::now();
    let season=SeasonReference {id:season_id, library_id, season_number:SeasonNumber::new(1),series_id:series.id,tmdb_series_id:series.tmdb_id,details:serde_json::from_value(serde_json::json!({"id":series.tmdb_id,"season_number":1,"name":"Season 1","episode_count":1,"external_ids":{},"images":ferrex_model::image::MediaImages::default()})).unwrap(), endpoint:ferrex_model::urls::SeasonURL::from_string("/season/fixture".into()),discovered_at:now,created_at:now,theme_color:None};
    let mut file = movie_reference(
        library_id,
        MovieBatchId::new(1).unwrap(),
        series.tmdb_id,
    )
    .file;
    file.media_id = MediaID::Episode(episode_id);
    let episode=EpisodeReference {id:episode_id,library_id,episode_number:EpisodeNumber::new(1),season_number:SeasonNumber::new(1),season_id,series_id:series.id,tmdb_series_id:series.tmdb_id,details:serde_json::from_value(serde_json::json!({"id":series.tmdb_id,"episode_number":1,"season_number":1,"name":"Episode 1","cast":[],"external_ids":{},"images":ferrex_model::image::MediaImages::default()})).unwrap(),endpoint:ferrex_model::urls::EpisodeURL::from_string("/episode/fixture".into()),file,discovered_at:now,created_at:now};
    SeriesBundleResponse {
        library_id,
        series_id: series.id,
        series: series.clone(),
        seasons: vec![season],
        episodes: vec![episode],
    }
}

type Calls = Arc<Mutex<Vec<(String, serde_json::Value)>>>;

/// Mirror Core Home normalization for the valid simple queries in this fixture.
/// A missing library request query still returns its canonical owner/kind query;
/// the production client keeps validating every response unchanged.
fn normalized_home_fixture_query(
    key: ferrex_core::api::types::home_rows::HomeRowKey,
    query: Option<
        ferrex_core::api::types::collection_authoring::CollectionBrowseQuery,
    >,
) -> Option<ferrex_core::api::types::collection_authoring::CollectionBrowseQuery>
{
    use ferrex_core::{
        api::types::{
            collection_authoring::CollectionBrowseQuery,
            home_rows::{HomeLibraryMediaKind, HomeRowKey},
        },
        query::types::{
            MediaFilters, MediaTypeFilter, SearchField, SortCriteria,
        },
    };
    let HomeRowKey::Library {
        library_id,
        media_kind,
    } = key
    else {
        assert!(query.is_none(), "curated fixture requests have no query");
        return None;
    };
    let kind = match media_kind {
        HomeLibraryMediaKind::Movie => MediaTypeFilter::Movie,
        HomeLibraryMediaKind::Series => MediaTypeFilter::Series,
    };
    let mut query = query.unwrap_or_else(|| CollectionBrowseQuery {
        filters: MediaFilters::default(),
        search: None,
        expression: None,
        sort: SortCriteria::default(),
    });
    query.filters.library_ids.sort();
    query.filters.library_ids.dedup();
    if query.filters.library_ids.is_empty() {
        query.filters.library_ids.push(library_id.0);
    }
    assert_eq!(query.filters.library_ids, [library_id.0]);
    assert!(query.filters.media_type.is_none_or(|value| value == kind));
    query.filters.media_type = Some(kind);
    for genre in &mut query.filters.genres {
        *genre = genre.trim().to_lowercase();
    }
    query.filters.genres.sort();
    query.filters.genres.dedup();
    let mut unsupported = query.expression.is_some()
        || query.sort.secondary.is_some()
        || query.filters.genres.iter().any(|value| !value.is_ascii());
    if let Some(search) = &mut query.search {
        search.text = search.text.trim().to_owned();
        search.fields.sort_by_key(|field| match field {
            SearchField::Title => 0,
            SearchField::Overview => 1,
            SearchField::Cast => 2,
            SearchField::Crew => 3,
            SearchField::Genre => 4,
            SearchField::All => 5,
        });
        search.fields.dedup();
        unsupported |= search.fuzzy
            || !search.text.is_ascii()
            || search.fields.iter().any(|field| {
                !matches!(field, SearchField::Title | SearchField::Overview)
            });
    }
    if !unsupported && query.search.as_ref().is_some_and(|s| s.text.is_empty())
    {
        query.search = None;
    }
    Some(query)
}
#[derive(Clone, Copy, Debug)]
enum Prefix {
    Legacy,
    Inline,
    Broken,
    Oversized,
}
struct HttpFixture {
    body_bytes: Arc<AtomicU64>,
    url: String,
    calls: Calls,
    /// What the server answers for content access.
    access: Arc<std::sync::Mutex<ContentAccessSnapshot>>,
    stop: Arc<AtomicBool>,
    list_available: Arc<AtomicBool>,
    access_available: Arc<AtomicBool>,
    preparing: Arc<AtomicBool>,
    first_cards: Arc<Mutex<Prefix>>,
    rich: Arc<AtomicBool>,
    supported: Arc<AtomicBool>,
    home_supported: Arc<AtomicBool>,
    empty_curated: Arc<AtomicBool>,
    missing_home_summaries: Arc<AtomicBool>,
    home_theme_bytes: Arc<AtomicU64>,
    bulk_episode_count: Arc<AtomicU64>,
    catalog_sequence: Arc<AtomicI64>,
    watch_sequence: Arc<AtomicI64>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Drop for HttpFixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.thread.take().unwrap().join().unwrap();
    }
}
impl HttpFixture {
    fn new(
        grant: ContentAccessSnapshot,
        movies: Vec<Media>,
        libraries: Vec<Library>,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let calls = Calls::default();
        let ledger = calls.clone();
        let body_bytes = Arc::new(AtomicU64::new(0));
        let sent = body_bytes.clone();
        let access = Arc::new(std::sync::Mutex::new(grant.clone()));
        let answer = access.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        let list_available = Arc::new(AtomicBool::new(true));
        let serve_list = list_available.clone();
        let access_available = Arc::new(AtomicBool::new(true));
        let serve_access = access_available.clone();
        let preparing = Arc::new(AtomicBool::new(false));
        let prepare_once = preparing.clone();
        let first_cards = Arc::new(Mutex::new(Prefix::Legacy));
        let send_first = first_cards.clone();
        let rich = Arc::new(AtomicBool::new(false));
        let rich_enabled = rich.clone();
        let supported = Arc::new(AtomicBool::new(true));
        let supports_cards = supported.clone();
        let home_supported = Arc::new(AtomicBool::new(false));
        let supports_home = home_supported.clone();
        let empty_curated = Arc::new(AtomicBool::new(false));
        let hide_curated = empty_curated.clone();
        let missing_home_summaries = Arc::new(AtomicBool::new(false));
        let omit_home_summaries = missing_home_summaries.clone();
        let home_theme_bytes = Arc::new(AtomicU64::new(0));
        let theme_bytes = home_theme_bytes.clone();
        let catalog_sequence = Arc::new(AtomicI64::new(7));
        let catalog_revision = catalog_sequence.clone();
        let watch_sequence = Arc::new(AtomicI64::new(8));
        let watch_revision = watch_sequence.clone();
        let bulk_episode_count = Arc::new(AtomicU64::new(0));
        let bulk_count = bulk_episode_count.clone();
        let thread = std::thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                let (mut socket, _) = match listener.accept() {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = vec![];
                let mut buffer = [0; 8192];
                let (path, body, head) = loop {
                    let n = socket.read(&mut buffer).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&buffer[..n]);
                    if let Some(end) =
                        bytes.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        let header = String::from_utf8_lossy(&bytes[..end]);
                        let length = header
                            .lines()
                            .find_map(|s| {
                                s.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|s| {
                                        s.trim().parse::<usize>().ok()
                                    })
                            })
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + length {
                            let path = header
                                .lines()
                                .next()
                                .unwrap()
                                .split_whitespace()
                                .nth(1)
                                .unwrap()
                                .to_owned();
                            let body = if length == 0 {
                                serde_json::Value::Null
                            } else {
                                serde_json::from_slice(
                                    &bytes[end + 4..end + 4 + length],
                                )
                                .unwrap()
                            };
                            break (path, body, header.into_owned());
                        }
                    }
                };
                ledger.lock().unwrap().push((path.clone(), body.clone()));
                if path == "/api/v1/libraries/indices/all"
                    && prepare_once.swap(false, Ordering::SeqCst)
                {
                    let body = br#"{"error":{"message":"catalog_index_preparing","code":"catalog_index_preparing","status":409,"retry_after_seconds":1}}"#;
                    write!(socket, "HTTP/1.1 409 Conflict\r\nRetry-After: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                    socket.write_all(body).unwrap();
                    continue;
                }
                if rich_enabled.load(Ordering::SeqCst)
                    && (path.ends_with("/movie-batches")
                        || path.ends_with("/series-bundles"))
                {
                    let id = path
                        .split('/')
                        .nth(4)
                        .and_then(|id| Uuid::parse_str(id).ok())
                        .unwrap();
                    let library_id = ferrex_core::player_prelude::LibraryId(id);
                    let selected =
                        movies.iter().filter(|m| owner(m) == library_id);
                    let body = if path.ends_with("/movie-batches") {
                        let batch_id = MovieBatchId::new(1).unwrap();
                        let movies = selected
                            .filter_map(|m| {
                                if let Media::Movie(m) = m {
                                    Some((**m).clone())
                                } else {
                                    None
                                }
                            })
                            .collect();
                        let batch = MovieReferenceBatchResponse {
                            library_id,
                            batch_id,
                            movies,
                        };
                        let bytes =
                            rkyv::to_bytes::<rkyv::rancor::Error>(&batch)
                                .unwrap()
                                .to_vec();
                        rkyv::to_bytes::<rkyv::rancor::Error>(
                            &MovieReferenceBatchBundleResponse {
                                library_id,
                                batches: vec![MovieReferenceBatchBlob {
                                    batch_id,
                                    bytes,
                                }],
                            },
                        )
                        .unwrap()
                    } else {
                        let bundles = selected
                            .filter_map(|m| {
                                if let Media::Series(series) = m {
                                    Some((
                                        SeriesBundleBlob {
                                            series_id: series.id,
                                            bytes: rkyv::to_bytes::<
                                                rkyv::rancor::Error,
                                            >(
                                                &series_bundle(series)
                                            )
                                            .unwrap()
                                            .to_vec(),
                                        },
                                        1,
                                    ))
                                } else {
                                    None
                                }
                            })
                            .collect();
                        rkyv::to_bytes::<rkyv::rancor::Error>(
                            &SeriesBundleBundleResponse {
                                library_id,
                                bundles,
                            },
                        )
                        .unwrap()
                    };
                    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
                    sent.fetch_add(body.len() as u64, Ordering::Relaxed);
                    socket.write_all(&body).unwrap();
                    continue;
                }
                if let Some(id) = path
                    .split("/series-bundles/")
                    .nth(1)
                    .and_then(|id| Uuid::parse_str(id).ok())
                {
                    let series = movies
                        .iter()
                        .find_map(|m| match m {
                            Media::Series(s) if s.id.0 == id => Some(s),
                            _ => None,
                        })
                        .unwrap();
                    let mut bundle = series_bundle(series);
                    let count = bulk_count.load(Ordering::SeqCst);
                    if count > 0 {
                        let episode = bundle.episodes[0].clone();
                        bundle.episodes = (0..count)
                            .map(|i| {
                                let mut item = episode.clone();
                                item.id = EpisodeID(Uuid::from_u128(
                                    300_000
                                        + series.tmdb_id as u128
                                        + i as u128 * 1000,
                                ));
                                item.episode_number =
                                    EpisodeNumber::new((i + 1) as u16);
                                item.file.media_id = MediaID::Episode(item.id);
                                item
                            })
                            .collect();
                        // One duplicate and one Specials episode challenge concrete expansion.
                        bundle.episodes.push(bundle.episodes[0].clone());
                        let mut special = episode;
                        special.id = EpisodeID(Uuid::from_u128(900_000));
                        special.season_number = SeasonNumber::new(0);
                        special.file.media_id = MediaID::Episode(special.id);
                        let mut season = bundle.seasons[0].clone();
                        season.id = SeasonID(Uuid::from_u128(900_001));
                        season.season_number = SeasonNumber::new(0);
                        special.season_id = season.id;
                        bundle.seasons.push(season);
                        bundle.episodes.push(special);
                    }
                    let body =
                        rkyv::to_bytes::<rkyv::rancor::Error>(&bundle).unwrap();
                    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
                    sent.fetch_add(body.len() as u64, Ordering::Relaxed);
                    socket.write_all(&body).unwrap();
                    continue;
                }
                if path == "/api/v1/libraries"
                    && serve_list.load(Ordering::SeqCst)
                {
                    let body =
                        rkyv::to_bytes::<rkyv::rancor::Error>(&libraries)
                            .unwrap();
                    write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                    sent.fetch_add(body.len() as u64, Ordering::Relaxed);
                    let _ = socket.write_all(&body);
                    continue;
                }
                let stamp = AllLibraryIndexStamp {
                    account_id: grant.account_id,
                    server_id: grant.server_id,
                    policy_revision: grant.policy_revision,
                    corpus_revision: grant.corpus_revision,
                    catalog_sequence: catalog_revision.load(Ordering::SeqCst),
                    watch_sequence: watch_revision.load(Ordering::SeqCst),
                };
                let summary = |id| {
                    let media =
                        movies.iter().find(|m| m.media_id() == id).unwrap();
                    ResolvedMediaCard {
                        media_id: id,
                        library_id: Some(owner(media)),
                        summary: Some(MediaCardSummary {
                            facts: Default::default(),
                            title: format!("Distinct summary {id}"),
                            year: Some(2026),
                            synopsis: Some(format!(
                                "Unique synopsis for {id}: 東京 and Unicode retain native shaping."
                            )),
                            poster_iid: Some(Uuid::from_u128(80)),
                            backdrop_iid: Some(Uuid::from_u128(81)),
                            theme_color: None,
                            available_seasons: None,
                            number_of_seasons: None,
                        }),
                    }
                };
                let response = match path.as_str() {
                    "/api/v1/channels/capabilities" => {
                        let mut capability=serde_json::to_value(ferrex_core::api::types::channels::ChannelCapabilities::default()).unwrap();
                        capability["personal_channels"] = serde_json::json!({"version":1,"definition_schema_version":2,"session_schema_version":2,"source_orders":[],"turn_lengths":[],"collection_processing":[],"progress_policies":[],"independent_start":[],"caught_up":[],"follow":false,"identified_ordinary_viewings":true,"manual_watch_commands":true,"bulk_watch_commands":true,"undo":true,"max_sources":50,"max_turn_items":50,"max_forecast_items":50,"refresh_after_ms":30000});
                        Some(capability)
                    }
                    target
                        if matches!(
                            target.split('?').next(),
                            Some(
                                "/api/v1/watch/bulk/preview"
                                    | "/api/v1/watch/bulk"
                            )
                        ) =>
                    {
                        Some(
                            serde_json::json!({"resolved":1,"changed":1,"unchanged":0,"ordinary_watch_revision":9}),
                        )
                    }
                    "/api/v1/users/me/content-access"
                        if serve_access.load(Ordering::SeqCst) =>
                    {
                        Some(
                            serde_json::to_value(&*answer.lock().unwrap())
                                .unwrap(),
                        )
                    }
                    "/api/v1/libraries/indices/capabilities" => Some(
                        serde_json::to_value(CatalogIndicesCapabilities {
                            schema_version: 1,
                            all_libraries_v1: true,
                            card_summaries_v1: supports_cards
                                .load(Ordering::SeqCst),
                            library_scoped_indices_v1: supports_cards
                                .load(Ordering::SeqCst),
                            supported_sorts: vec![
                                SortBy::Title,
                                SortBy::Rating,
                            ],
                            supported_filter_modes: vec![],
                            max_members: 100_000,
                            home_row_windows_v1: supports_home
                                .load(Ordering::SeqCst),
                        })
                        .unwrap(),
                    ),
                    "/api/v1/home/rows:read" => {
                        use ferrex_core::api::types::home_rows::*;
                        let request: ReadHomeRowsRequest =
                            serde_json::from_value(body).unwrap();
                        let windows = request.windows.into_iter().map(|mut window| {
                            window.query = normalized_home_fixture_query(window.row_key, window.query);
                            let curated = !matches!(window.row_key, HomeRowKey::Library { .. });
                            let selected = movies.iter().filter(|media| (!curated || !hide_curated.load(Ordering::SeqCst)) && match window.row_key {
                                HomeRowKey::ContinueWatching => false,
                                HomeRowKey::RecentlyAddedMovies | HomeRowKey::RecentlyReleasedMovies => matches!(media, Media::Movie(_)),
                                HomeRowKey::RecentlyAddedSeries | HomeRowKey::RecentlyReleasedSeries => matches!(media, Media::Series(_)),
                                HomeRowKey::Library { library_id, media_kind } => owner(media) == library_id && matches!((media_kind, media), (HomeLibraryMediaKind::Movie, Media::Movie(_)) | (HomeLibraryMediaKind::Series, Media::Series(_))),
                            }).take(if curated { 50 } else { usize::MAX }).collect::<Vec<_>>();
                            HomeRowWindowResponse {
                                row_key: window.row_key, normalized_query: window.query,
                                query_hash: format!("fixture-{:?}", window.row_key),
                                ordering_profile: match window.row_key {
                                    HomeRowKey::ContinueWatching => HomeRowOrderingProfile::ContinueActivity,
                                    HomeRowKey::Library { .. } => HomeRowOrderingProfile::LibraryQuery,
                                    _ => HomeRowOrderingProfile::RecentNewestKnown,
                                }, order_revision: HOME_ROWS_ORDER_REVISION,
                                total: Some(selected.len() as u32), start: window.start,
                                state: if selected.is_empty() { HomeRowWindowState::Empty } else { HomeRowWindowState::Ready },
                                members: selected.into_iter().skip(window.start as usize).take(window.limit as usize).map(|media| HomeRowMember {
                                    media_id: media.media_id(), library_id: owner(media),
                                    summary: (!omit_home_summaries.load(Ordering::SeqCst)).then(|| MediaCardSummary {
                                        facts: Default::default(),
                                        title: match media {
                                            Media::Movie(movie) => movie.title.as_str(),
                                            Media::Series(series) => series.title.as_str(),
                                            _ => unreachable!(),
                                        }.to_owned(), year: None, synopsis: None,
                                        poster_iid: Some(Uuid::from_u128(900)), backdrop_iid: None,
                                        theme_color: Some(if theme_bytes.load(Ordering::SeqCst) == 0 { "#314159".into() } else { "x".repeat(theme_bytes.load(Ordering::SeqCst) as usize) }), available_seasons: None, number_of_seasons: None,
                                    }), watch: None, playback: None,
                                }).collect(), error: None,
                            }
                        }).collect();
                        let response = ReadHomeRowsResponse {
                            schema_version: HOME_ROWS_VERSION,
                            request_id: request.request_id,
                            stamp,
                            windows,
                        };
                        assert!(
                            serde_json::to_vec(&response).unwrap().len()
                                <= HOME_ROWS_MAX_RESPONSE_BYTES
                        );
                        Some(serde_json::to_value(response).unwrap())
                    }
                    "/api/v1/libraries/indices/all" => {
                        let req: AllLibraryIndicesRequest =
                            serde_json::from_value(body).unwrap();
                        let selected = req.library_id.map_or_else(
                            || grant.permitted_library_ids.clone(),
                            |id| vec![id],
                        );
                        let items = movies
                            .iter()
                            .rev()
                            .filter(|m| selected.contains(&owner(m)))
                            .map(|m| CatalogIndexEntry {
                                library_id: owner(m),
                                media_id: m.media_id(),
                            })
                            .collect::<Vec<_>>();
                        let query = expected_query(&req.filters, &selected);
                        let ids = items
                            .iter()
                            .map(|m| m.media_id)
                            .collect::<Vec<_>>();
                        let observation = BrowseCollectionObservation { query_hash: ferrex_core::application::lab_selection::canonical_hash(&query).unwrap(), ordered_membership_hash: ferrex_core::application::lab_selection::canonical_hash(&ids).unwrap(), member_count: items.len(), authority: ferrex_core::api::types::collection_authoring::CollectionAuthoringAuthority { server_id: grant.server_id, policy_revision: grant.policy_revision, corpus_revision: grant.corpus_revision } };
                        let index = AllLibraryIndicesResponse {
                            sort_groups: vec![],
                            sort_values: vec![],
                            schema_version: 1,
                            request_id: req.request_id,
                            stamp,
                            movies: items
                                .iter()
                                .enumerate()
                                .filter_map(|(i, m)| {
                                    matches!(m.media_id, MediaID::Movie(_))
                                        .then_some(i as u32)
                                })
                                .collect(),
                            series: items
                                .iter()
                                .enumerate()
                                .filter_map(|(i, m)| {
                                    matches!(m.media_id, MediaID::Series(_))
                                        .then_some(i as u32)
                                })
                                .collect(),
                            counts: CatalogPartitionCounts {
                                movies: CatalogPartitionCount {
                                    total: items
                                        .iter()
                                        .filter(|m| {
                                            matches!(
                                                m.media_id,
                                                MediaID::Movie(_)
                                            )
                                        })
                                        .count(),
                                    matched: items
                                        .iter()
                                        .filter(|m| {
                                            matches!(
                                                m.media_id,
                                                MediaID::Movie(_)
                                            )
                                        })
                                        .count(),
                                },
                                series: CatalogPartitionCount {
                                    total: items
                                        .iter()
                                        .filter(|m| {
                                            matches!(
                                                m.media_id,
                                                MediaID::Series(_)
                                            )
                                        })
                                        .count(),
                                    matched: items
                                        .iter()
                                        .filter(|m| {
                                            matches!(
                                                m.media_id,
                                                MediaID::Series(_)
                                            )
                                        })
                                        .count(),
                                },
                            },
                            items,
                            complete: true,
                            normalized_query: Some(query),
                            observation: Some(observation),
                        };
                        let count = head.lines().find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            if !name.eq_ignore_ascii_case(FIRST_CARDS_V1) {
                                return None;
                            }
                            value.trim().parse::<usize>().ok()
                        });
                        let prefix = *send_first.lock().unwrap();
                        if let Some(n) =
                            count.filter(|_| !matches!(prefix, Prefix::Legacy))
                        {
                            assert!((1..=MEDIA_CARDS_LIMIT).contains(&n));
                            let first_cards = ResolveMediaCardsResponse {
                                schema_version: MEDIA_CARDS_VERSION,
                                request_id: index.request_id,
                                stamp: index.stamp.clone(),
                                items: index
                                    .movies
                                    .iter()
                                    .chain(&index.series)
                                    .take(n)
                                    .map(|&i| {
                                        summary(
                                            index.items[i as usize].media_id,
                                        )
                                    })
                                    .collect(),
                            };
                            let mut data = serde_json::to_value(BrowsePageV1 {
                                index,
                                first_cards,
                            })
                            .unwrap();
                            match prefix {
                                Prefix::Broken => {
                                    data["first_cards"] =
                                        serde_json::json!({"items":123})
                                }
                                Prefix::Oversized => {
                                    data["first_cards"]["items"][0]["summary"]
                                        ["title"] = "a"
                                        .repeat(MEDIA_CARDS_MAX_RESPONSE_BYTES)
                                        .into()
                                }
                                _ => {}
                            }
                            Some(data)
                        } else {
                            Some(serde_json::to_value(index).unwrap())
                        }
                    }
                    "/api/v1/media/cards:resolve" => {
                        let req: ResolveMediaCardsRequest =
                            serde_json::from_value(body).unwrap();
                        if req
                            .expected
                            .as_ref()
                            .is_some_and(|expected| expected != &stamp)
                        {
                            let body=br#"{"error":{"status":409,"message":"media_card_index_changed"}}"#;
                            write!(socket,"HTTP/1.1 409 Conflict\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
                            sent.fetch_add(
                                body.len() as u64,
                                Ordering::Relaxed,
                            );
                            let _ = socket.write_all(body);
                            continue;
                        }
                        let items =
                            req.media_ids.into_iter().map(summary).collect();
                        Some(
                            serde_json::to_value(ResolveMediaCardsResponse {
                                schema_version: 1,
                                request_id: req.request_id,
                                stamp,
                                items,
                            })
                            .unwrap(),
                        )
                    }
                    "/api/v1/media/references:resolve" => {
                        let req: ResolveMediaReferencesRequest =
                            serde_json::from_value(body).unwrap();
                        let items = req
                            .media_ids
                            .into_iter()
                            .map(|id| {
                                let media = movies
                                    .iter()
                                    .find(|m| m.media_id() == id)
                                    .unwrap()
                                    .clone();
                                ResolvedMediaReference {
                                    media_id: id,
                                    library_id: Some(owner(&media)),
                                    reference: Some(media),
                                }
                            })
                            .collect();
                        Some(
                            serde_json::to_value(
                                ResolveMediaReferencesResponse {
                                    schema_version: 1,
                                    request_id: req.request_id,
                                    authority: req.expected.unwrap(),
                                    items,
                                },
                            )
                            .unwrap(),
                        )
                    }
                    _ => None,
                };
                let (status, body) = response.map_or(
                    (404, br#"{"error":{"message":"unavailable"}}"#.to_vec()),
                    |value| {
                        let envelope =
                            serde_json::to_value(ApiResponse::success(value))
                                .unwrap();
                        let envelope = if path.ends_with("/content-access") {
                            ferrex_player_api::testing::stubs::api::with_lease(
                                envelope, &head,
                            )
                        } else {
                            envelope
                        };
                        (200, serde_json::to_vec(&envelope).unwrap())
                    },
                );
                write!(socket,"HTTP/1.1 {status} Result\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
                sent.fetch_add(body.len() as u64, Ordering::Relaxed);
                let _ = socket.write_all(&body);
            }
        });
        Self {
            url,
            body_bytes,
            access,
            calls,
            stop,
            list_available,
            access_available,
            thread: Some(thread),
            preparing,
            first_cards,
            rich,
            supported,
            home_supported,
            empty_curated,
            missing_home_summaries,
            home_theme_bytes,
            bulk_episode_count,
            catalog_sequence,
            watch_sequence,
        }
    }
}
async fn output(task: Task<DomainMessage>) -> DomainMessage {
    let mut stream =
        iced_runtime::task::into_stream(task).expect("a real read is queued");
    while let Some(action) = stream.next().await {
        if let iced_runtime::Action::Output(message) = action {
            return message;
        }
    }
    panic!("no reducer completion")
}
fn apply(
    state: &mut State,
    message: DomainMessage,
) -> crate::common::messages::DomainUpdateResult {
    match message {
        DomainMessage::Ui(UiMessage::Library(message)) => {
            library_ui::update_library_ui(state, message)
        }
        DomainMessage::LibraryStartup(message) => {
            crate::common::messages::DomainUpdateResult::task(
                crate::domains::library::startup::update(state, message),
            )
        }
        _ => panic!("wrong domain completion"),
    }
}
async fn fixture() -> (State, HttpFixture, Vec<Library>) {
    fixture_with_movies(80).await
}
async fn fixture_with_movies(
    movie_count: u64,
) -> (State, HttpFixture, Vec<Library>) {
    fixture_with_libraries(movie_count, 2).await
}
async fn fixture_with_libraries(
    movie_count: u64,
    movie_library_count: usize,
) -> (State, HttpFixture, Vec<Library>) {
    fixture_with_metadata(movie_count, movie_library_count, 0).await
}
async fn fixture_with_metadata(
    movie_count: u64,
    movie_library_count: usize,
    overview_bytes: usize,
) -> (State, HttpFixture, Vec<Library>) {
    let stub = TestApiService::new("fixture");
    let user = stub.fetch_current_user().await.unwrap();
    let mut libraries = (0..movie_library_count)
        .map(|i| {
            Library::new(format!("Movies {i}"), LibraryType::Movies, vec![])
        })
        .collect::<Vec<_>>();
    libraries.push(Library::new("Shows".into(), LibraryType::Series, vec![]));
    let now = chrono::Utc::now();
    let grant = ContentAccessSnapshot {
        account_id: user.id,
        server_id: Uuid::from_u128(2),
        policy_revision: 3,
        corpus_revision: 4,
        permitted_library_ids: libraries.iter().map(|l| l.id).collect(),
        verified_at: now,
        expires_at: now + chrono::Duration::hours(1),
    };
    let mut movies: Vec<Media> = (1..=movie_count)
        .map(|i| {
            let mut reference = movie_reference(
                libraries[i as usize % movie_library_count].id,
                MovieBatchId::new(1).unwrap(),
                i,
            );
            if overview_bytes > 0 {
                reference.details.overview = Some("x".repeat(overview_bytes));
            }
            Media::Movie(Box::new(reference))
        })
        .collect();
    movies.extend((1..=40).map(|i| {
        Media::Series(Box::new(series(libraries[movie_library_count].id, i)))
    }));
    let server = HttpFixture::new(grant.clone(), movies, libraries.clone());
    let client = ApiClient::new(server.url.clone());
    client
        .set_token(Some(AuthToken {
            access_token: "isolated-fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: Some(user.id),
            scope: Default::default(),
        }))
        .await;
    let mut state = State::new(server.url.clone());
    state.api_service = Arc::new(ApiClientAdapter::new(Arc::new(client)));
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.user_permissions =
        Some(ferrex_core::domain::users::rbac::UserPermissions {
            user_id: user.id,
            ..Default::default()
        });
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user,
        mode: AuthenticationMode::Online,
    };
    state.content_access = Some(
        ferrex_player_api::testing::stubs::api::access_receipt(grant),
    );
    crate::connection::testing::bind(&mut state);
    state.disk_media_repo_cache = None;
    state.window_size = iced::Size::new(1280., 900.);
    state.domains.ui.state.scope = Scope::BrowseAll;
    let surfaces = library_surface::retained_mut(&mut state);
    surfaces.preference_load = library_surface::PreferenceLoadState::Ready;
    surfaces.preferences.browse = ViewMode::Wide;
    (state, server, libraries)
}

async fn metadata(state: &mut State, libraries: Vec<Library>) {
    let message = output(catalogue_bootstrap::update(
        state,
        catalogue_bootstrap::Message::Requested(libraries),
    ))
    .await;
    drop(apply(state, message));
    assert!(!catalogue_bootstrap::rich_ready(state));
}
async fn capabilities(state: &mut State) {
    library_surface::retained_mut(state).preference_load =
        library_surface::PreferenceLoadState::Ready;
    let message = output(card_summaries::reconcile(state)).await;
    drop(apply(state, message));
    assert!(card_summaries::support(state).is_some());
}
fn assert_no_rich(calls: &Calls) {
    assert!(
        calls
            .lock()
            .unwrap()
            .iter()
            .all(|(p, _)| !p.contains("references:resolve")
                && !p.contains("bundle")
                && !p.contains("batches")),
        "passive Wide made a rich request"
    );
}
#[path = "first_cards_tests.rs"]
mod first_cards_tests;
#[path = "jump_tests.rs"]
mod jump_tests;

#[tokio::test]
async fn cold_all_prepares_only_the_clicked_identity_in_both_layouts() {
    for mode in [ViewMode::Wide, ViewMode::Posters] {
        cold_all_before_clicked_details(mode).await;
    }
}

async fn cold_all_before_clicked_details(mode: ViewMode) {
    let (mut state, server, libraries) = fixture().await;
    library_surface::retained_mut(&mut state).preferences.browse = mode;
    metadata(&mut state, libraries).await;
    assert!(
        iced_runtime::task::into_stream(catalogue_bootstrap::reconcile(
            &mut state
        ))
        .is_none()
    );
    library_surface::retained_mut(&mut state).preference_load =
        library_surface::PreferenceLoadState::Ready;
    assert!(
        iced_runtime::task::into_stream(catalogue_bootstrap::reconcile(
            &mut state
        ))
        .is_none()
    );
    capabilities(&mut state).await;
    assert!(
        iced_runtime::task::into_stream(catalogue_bootstrap::reconcile(
            &mut state
        ))
        .is_none()
    );
    let message = output(reconcile(&mut state)).await;
    drop(apply(&mut state, message));
    let message = output(card_summaries::ensure_browse(&mut state)).await;
    drop(apply(&mut state, message));
    let key = applied(&state).unwrap().index.movies[0];
    assert!(
        card_summaries::lookup(&state, key.media_id, Some(key.library_id))
            .unwrap()
            .summary
            .is_some()
    );
    assert!(
        state
            .domains
            .ui
            .state
            .repo_accessor
            .qualified_media(
                state.content_access.as_ref().unwrap(),
                None,
                &[ferrex_player_repository::QualifiedMediaQuery {
                    media_id: key.media_id,
                    expected_library: Some(key.library_id)
                }]
            )
            .unwrap()
            .records[0]
            .is_none()
    );
    assert_no_rich(&server.calls);
    let message = output(
        browse_actions::update(
            &mut state,
            browse_actions::Message::Start(
                key,
                browse_actions::Action::Details,
            ),
        )
        .task,
    )
    .await;
    drop(apply(&mut state, message));
    assert!(
        matches!(state.domains.ui.state.view,ViewState::MovieDetail {movie_id,..} if MediaID::Movie(movie_id)==key.media_id)
    );
    let reads = server
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(p, _)| p.ends_with("references:resolve"))
        .map(|(_, body)| body["media_ids"].as_array().unwrap().len())
        .collect::<Vec<_>>();
    assert_eq!(reads, vec![1]);
    assert!(!catalogue_bootstrap::rich_ready(&state));
}
#[tokio::test]
async fn cold_individual_order_and_accepted_save_query_need_no_archives() {
    for mode in [ViewMode::Wide, ViewMode::Posters] {
        cold_individual_order_and_save(mode).await;
    }
}

async fn cold_individual_order_and_save(mode: ViewMode) {
    let (mut state, server, libraries) = fixture().await;
    let id = libraries[0].id;
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    state.domains.ui.state.scope = Scope::Library(id);
    state.tab_manager.set_active_tab(TabId::Library(id));
    library_surface::retained_mut(&mut state).preferences.browse = mode;
    assert!(
        startup_outputs(catalogue_bootstrap::reconcile(&mut state))
            .await
            .is_empty()
    );
    let message = output(scoped_indices::reconcile(&mut state)).await;
    drop(apply(&mut state, message));
    let keys = scoped_indices::keys(&state, id).unwrap();
    assert_eq!(keys.len(), 40);
    assert!(keys.iter().all(|k| k.library_id == id));
    assert!(keys[0].media_id.as_uuid() > keys[1].media_id.as_uuid());
    let before = library_ui::query_state::capture_browse_save(&state).unwrap();
    state
        .domains
        .ui
        .state
        .selected_genres
        .push(ferrex_core::player_prelude::UiGenre::Drama);
    library_ui::query_state::capture(&mut state);
    let after = library_ui::query_state::capture_browse_save(&state).unwrap();
    assert_eq!(before.request, after.request);
    let ferrex_player_api::collection_authoring::BrowseCollectionInput::Expression{query}=after.input else{panic!("must retain scoped normalized server query")};
    assert_eq!(query.filters.library_ids, vec![id.0]);
    assert!(query.filters.genres.is_empty());
    let message = output(card_summaries::ensure_browse(&mut state)).await;
    drop(apply(&mut state, message));
    assert_no_rich(&server.calls);
    assert!(
        server
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _)| p.ends_with("indices/all"))
            .all(|(_, body)| body["library_id"]
                == serde_json::to_value(id).unwrap())
    );
}
#[tokio::test]
async fn poster_window_fills_past_first_batch_and_menu_checks_current_owner() {
    use crate::domains::ui::{
        menu::{self, MenuButton, PosterMenuMessage},
        views::library_surface::SurfaceId,
    };
    let (mut state, server, libraries) = fixture_with_movies(200).await;
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    let surface = library_surface::retained_mut(&mut state);
    surface.preferences.browse = ViewMode::Posters;
    surface.surface_mut(SurfaceId::BrowseAll).viewport_height = 18000.;
    let index = output(reconcile(&mut state)).await;
    drop(apply(&mut state, index));
    for _ in 0..2 {
        let cards = output(card_summaries::ensure_browse(&mut state)).await;
        drop(apply(&mut state, cards));
    }
    let media = applied(&state).unwrap().index.movies[50];
    let poster = browse_actions::poster_key(media);
    let can_explore = |state: &State, poster| {
        matches!(
            browse_actions::poster_message(
                state,
                &poster,
                MenuButton::Connections
            ),
            Some(UiMessage::Connections(_))
        )
    };
    assert!(can_explore(&state, poster.clone()));
    for (button, action) in [
        (MenuButton::Details, browse_actions::Action::Details),
        (MenuButton::Play, browse_actions::Action::Play),
        (MenuButton::Save, browse_actions::Action::Save),
    ] {
        let Some(UiMessage::Library(
            library_ui::LibraryUiMessage::BrowseAction(
                browse_actions::Message::Start(target, kind),
            ),
        )) = browse_actions::poster_message(&state, &poster, button)
        else {
            panic!("missing typed menu action")
        };
        assert_eq!(target, media);
        assert_eq!(
            std::mem::discriminant(&kind),
            std::mem::discriminant(&action)
        );
    }
    let mut wrong = media;
    wrong.library_id = ferrex_core::player_prelude::LibraryId(Uuid::nil());
    assert!(!can_explore(&state, browse_actions::poster_key(wrong)));
    assert!(
        browse_actions::poster_message(
            &state,
            &browse_actions::poster_key(wrong),
            MenuButton::Play
        )
        .is_none()
    );
    drop(menu::poster_menu_update(
        &mut state,
        PosterMenuMessage::Open(poster.clone()),
    ));
    assert_eq!(
        state.domains.ui.state.poster_menu_open.as_ref(),
        Some(&poster)
    );
    drop(library_surface::change_browse_mode(
        &mut state,
        SurfaceId::BrowseAll,
        ViewMode::Wide,
    ));
    assert!(state.domains.ui.state.poster_menu_open.is_none());
    assert!(
        !state
            .domains
            .ui
            .state
            .poster_menu_states
            .contains_key(&poster)
    );
    assert!(!can_explore(&state, poster.clone()));
    // A queued event from the old widget must not latch an invisible menu.
    for event in [
        PosterMenuMessage::Open(poster.clone()),
        PosterMenuMessage::Start(poster.clone()),
        PosterMenuMessage::End(poster.clone()),
        PosterMenuMessage::Close(poster.clone()),
        PosterMenuMessage::ButtonClicked(poster.clone(), MenuButton::Play),
    ] {
        drop(menu::poster_menu_update(&mut state, event));
        assert!(state.domains.ui.state.poster_menu_open.is_none());
        assert!(
            !state
                .domains
                .ui
                .state
                .poster_menu_states
                .contains_key(&poster)
        );
        assert!(state.domains.ui.state.poster_anim_active_until.is_none());
    }
    assert!(
        browse_actions::poster_message(&state, &poster, MenuButton::Play)
            .is_none()
    );
    assert_no_rich(&server.calls);
    let sizes: Vec<_> = server
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(p, _)| p.ends_with("/cards:resolve"))
        .map(|(_, body)| body["media_ids"].as_array().unwrap().len())
        .collect();
    assert_eq!(sizes.len(), 2);
    assert!(sizes.into_iter().all(|n| n <= MEDIA_CARDS_LIMIT));
}

async fn startup_outputs(task: Task<DomainMessage>) -> Vec<DomainMessage> {
    let Some(mut stream) = iced_runtime::task::into_stream(task) else {
        return vec![];
    };
    let mut outputs = vec![];
    while let Some(action) =
        tokio::time::timeout(std::time::Duration::from_secs(5), stream.next())
            .await
            .expect("bounded startup callbacks")
    {
        if let iced_runtime::Action::Output(message) = action {
            outputs.push(message);
        }
    }
    outputs
}
fn startup_inner(message: &DomainMessage) -> &DomainMessage {
    match message {
        DomainMessage::ContentScoped { message, .. } => startup_inner(message),
        message => message,
    }
}
/// The Steam Machine case (formerly a bounded wait, `02015c87`): the server's
/// clock runs 10 s ahead, so its receipt's `verified_at` is in this client's
/// future. Over the v2 lease it is current as soon as it is read, nothing is
/// refetched or rewritten, and a login replacement still drops it.
#[tokio::test]
async fn server_clock_ahead_grant_is_current_at_once_and_cannot_survive_login_replacement()
 {
    // The lifecycle judges the lease (D6): a server clock ahead is current at
    // once, and a result for a replaced login is dropped (I2).
    use crate::connection::testing;
    for retire in [false, true] {
        let (mut state, _server, _) = fixture().await;
        let mut ahead = state.content_access.as_deref().cloned().unwrap();
        ahead.verified_at = chrono::Utc::now() + chrono::Duration::seconds(10);
        ahead.expires_at = ahead.verified_at + chrono::Duration::hours(1);
        let held = testing::hold_verification(&mut state).unwrap();
        if retire {
            let current = state.content_access.as_deref().cloned().unwrap();
            for reply in
                startup_outputs(testing::relogin(&mut state, current)).await
            {
                drop(crate::update::update(&mut state, reply));
            }
        }
        let task = testing::deliver(&mut state, held, Ok(ahead.clone()));
        for reply in startup_outputs(task).await {
            drop(crate::update::update(&mut state, reply));
        }
        assert!(chrono::Utc::now() < ahead.verified_at, "nothing waited");
        if retire {
            assert_ne!(
                state.content_access.as_deref(),
                Some(&ahead),
                "a receipt for the replaced login cannot enter the new one"
            );
        } else {
            assert_eq!(
                state.content_access.as_deref(),
                Some(&ahead),
                "granted before verified_at, timestamps and libraries unchanged"
            );
            assert!(state.domains.ui.state.error_message.is_none());
        }
    }
}
#[tokio::test]
async fn verification_between_bootstrap_callbacks_does_not_strand_posters() {
    use crate::domains::library::startup;
    let (mut state, server, _) = fixture().await;
    let grant = state.content_access.as_deref().cloned().unwrap();
    library_surface::retained_mut(&mut state).preference_load =
        library_surface::PreferenceLoadState::Idle;
    let initial = crate::update::update(
        &mut state,
        DomainMessage::Library(
            ferrex_player_library::messages::LibraryMessage::LoadLibraries,
        ),
    );
    let initial = startup_outputs(initial).await;
    // Nothing verifies access but the lifecycle.
    assert!(
        server
            .calls
            .lock()
            .unwrap()
            .iter()
            .all(|(path, _)| !path.contains("/content-access"))
    );
    let capability_request =
        card_summaries::pending_capabilities(&state).unwrap();
    // The lifecycle verifies again between the bootstrap's callbacks.
    let verified = crate::connection::testing::reverify(&mut state, Ok(grant));
    let (mut pending, initial): (Vec<_>, Vec<_>) =
        initial.into_iter().partition(|message| {
            matches!(
                startup_inner(message),
                DomainMessage::LibraryStartup(
                    startup::Message::LibrariesLoaded { .. }
                        | startup::Message::Loaded { .. }
                )
            )
        });
    pending.extend(startup_outputs(verified).await);
    assert_eq!(
        card_summaries::pending_capabilities(&state),
        Some(capability_request),
        "the renewed grant did not replace the pending capability request"
    );
    for old in initial {
        // Finishing an earlier callback may immediately issue the first
        // index or summary request. Drive those follow-ups too.
        pending.extend(
            startup_outputs(crate::update::update(&mut state, old)).await,
        );
    }
    assert!(library_surface::retained(&state).preferences_ready());
    assert_eq!(card_summaries::support(&state), Some(true));
    // Completions are deliberately applied in reverse order through the production router.
    // Metadata must follow the verified list; local preferences/capabilities may finish later.
    server.rich.store(true, Ordering::SeqCst);
    for _ in 0..12 {
        if pending.is_empty() {
            break;
        }
        let mut next = vec![];
        for message in pending.into_iter().rev() {
            next.extend(
                startup_outputs(crate::update::update(&mut state, message))
                    .await,
            );
            if library_surface::retained(&state).preferences_ready() {
                library_surface::retained_mut(&mut state).preferences.browse =
                    ViewMode::Posters;
            }
        }
        pending = next;
    }
    assert!(
        library_surface::retained(&state).preferences_ready(),
        "a verification must not lose the pending preference completion"
    );
    assert_eq!(card_summaries::support(&state), Some(true));
    assert!(card_summaries::indexed_browse(&state));
    let index=applied(&state).unwrap_or_else(|| panic!(
        "missing poster index, pending={:?}, error={:?}, scope={:?}, requests={:?}",
        pending_request(&state),retained(&state).error,state.domains.ui.state.scope,
        server.calls.lock().unwrap().iter().map(|(path,_)|path).collect::<Vec<_>>()
    ));
    let key = index.index.movies[0];
    assert!(
        card_summaries::lookup(&state, key.media_id, Some(key.library_id))
            .is_some_and(|card| card.summary.is_some()),
        "the first poster is still waiting"
    );
    assert_no_rich(&server.calls);
    assert!(catalogue_bootstrap::error(&state).is_none());
    let calls = server.calls.lock().unwrap();
    assert_eq!(
        calls
            .iter()
            .filter(|(path, _)| path == "/api/v1/libraries")
            .count(),
        1
    );
}

/// Another name does not change what an account may see, so only whoever
/// changed it can say that the list is out of date.
#[tokio::test]
async fn libraries_that_were_changed_are_read_again() {
    use crate::domains::library::startup;
    use ferrex_player_library::messages::LibraryMessage;
    let (mut state, server, _) = fixture().await;
    for (start, reads) in [
        (DomainMessage::Library(LibraryMessage::LoadLibraries), 1),
        (DomainMessage::LibraryStartup(startup::Message::Reload), 2),
    ] {
        let list =
            startup_reply(crate::update::update(&mut state, start)).await;
        let metadata =
            startup_reply(crate::update::update(&mut state, list)).await;
        drop(crate::update::update(&mut state, metadata));
        assert!(startup::error(&state).is_none());
        assert!(state.domains.library.state.repo_accessor.is_initialized());
        let calls = server.calls.lock().unwrap();
        let lists =
            calls.iter().filter(|(path, _)| path == "/api/v1/libraries");
        assert_eq!(lists.count(), reads);
    }
}

async fn startup_reply(task: Task<DomainMessage>) -> DomainMessage {
    startup_outputs(task)
        .await
        .into_iter()
        .find(|message| matches!(message, DomainMessage::LibraryStartup(_)))
        .expect("identified startup completion")
}
async fn replacement_client(state: &State) -> ApiClient {
    let client = ApiClient::new(state.server_url.clone());
    client
        .set_token(Some(AuthToken {
            access_token: "isolated-fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: Some(
                ContentTaskAuthority::capture(state).unwrap().account_id,
            ),
            scope: Default::default(),
        }))
        .await;
    client
}
#[tokio::test]
async fn startup_session_replacement_and_logout_reject_queued_work() {
    use crate::{connection::testing, domains::library::startup};
    use ferrex_player_library::messages::LibraryMessage;
    for metadata_pending in [false, true] {
        let (mut state, _server, _) = fixture().await;
        let grant = state.content_access.as_deref().cloned().unwrap();
        let old_session = startup::SessionScope::capture(&state).unwrap();
        let mut old = startup_reply(crate::update::update(
            &mut state,
            DomainMessage::Library(LibraryMessage::LoadLibraries),
        ))
        .await;
        if metadata_pending {
            old = startup_reply(crate::update::update(&mut state, old)).await;
        }
        // A new login of the same account: the lifecycle mints a new epoch.
        let relogin = testing::relogin(&mut state, grant.clone());
        assert_ne!(
            startup::SessionScope::capture(&state),
            Some(old_session.clone())
        );
        drop(relogin);
        let fresh = startup_reply(crate::update::update(
            &mut state,
            DomainMessage::Library(LibraryMessage::LoadLibraries),
        ))
        .await;
        drop(crate::update::update(&mut state, old));
        assert!(!state.domains.library.state.repo_accessor.is_initialized());
        // An obsolete result did not clear the fresh list request.
        let fresh_metadata =
            startup_reply(crate::update::update(&mut state, fresh)).await;
        drop(crate::update::update(&mut state, fresh_metadata));
        assert!(state.domains.library.state.repo_accessor.is_initialized());
        // Signing out ends the lifecycle's session (D6).
        let _ = crate::update::update(
            &mut state,
            DomainMessage::Auth(
                crate::domains::auth::messages::AuthMessage::Logout,
            ),
        );
        assert!(!state.domains.library.state.repo_accessor.is_initialized());
        assert!(card_summaries::pending_capabilities(&state).is_none());
        assert!(card_summaries::has_no_published_data(&state));
    }
}
#[tokio::test]
async fn startup_renewal_preserves_pending_but_revocation_and_expiry_cancel_it()
{
    use crate::connection::testing;
    use ferrex_player_library::messages::LibraryMessage;
    let (mut state, _server, _) = fixture().await;
    let list = startup_reply(crate::update::update(
        &mut state,
        DomainMessage::Library(LibraryMessage::LoadLibraries),
    ))
    .await;
    let mut renewed = state.content_access.as_deref().cloned().unwrap();
    renewed.verified_at = chrono::Utc::now();
    renewed.expires_at += chrono::Duration::minutes(1);
    let outputs =
        startup_outputs(testing::reverify(&mut state, Ok(renewed.clone())))
            .await;
    assert!(
        outputs.iter().all(|message| !matches!(
            message,
            DomainMessage::LibraryStartup(_)
        )),
        "renewal preserves the pending list"
    );
    let old_metadata =
        startup_reply(crate::update::update(&mut state, list)).await;
    let mut revoked = renewed;
    revoked.policy_revision += 1;
    revoked.permitted_library_ids.clear();
    // A changed policy is a new epoch: the pending work is fenced.
    drop(testing::reverify(&mut state, Ok(revoked)));
    let fresh_list = startup_reply(crate::update::update(
        &mut state,
        DomainMessage::Library(LibraryMessage::LoadLibraries),
    ))
    .await;
    drop(crate::update::update(&mut state, old_metadata));
    assert!(!state.domains.library.state.repo_accessor.is_initialized());
    assert!(card_summaries::has_no_published_data(&state));
    let fresh_metadata =
        startup_reply(crate::update::update(&mut state, fresh_list)).await;
    // The bootstrap installs under the lifecycle's current grant (D6), not
    // under a second verification of its own.
    drop(crate::update::update(&mut state, fresh_metadata));
    assert!(state.domains.library.state.repo_accessor.is_initialized());
    // The grant lapses on the suspend-inclusive clock: Ready ends at once.
    drop(testing::lapse(&mut state, 1));
    assert!(state.content_access.is_none());
    assert!(card_summaries::has_no_published_data(&state));
}
#[tokio::test]
async fn startup_explicit_refresh_retries_failed_list_and_metadata_without_automatic_retry()
 {
    use ferrex_player_library::messages::LibraryMessage;
    for list_failure in [true, false] {
        let (mut state, server, _) = fixture().await;
        if list_failure {
            server.list_available.store(false, Ordering::SeqCst);
        } else {
            // The metadata read finds no verified access: the lifecycle
            // withdrew its receipt (D6).
            state.api_service.publish_content_access(None);
        }
        let mut reply = startup_reply(crate::update::update(
            &mut state,
            DomainMessage::Library(LibraryMessage::LoadLibraries),
        ))
        .await;
        if !list_failure {
            reply =
                startup_reply(crate::update::update(&mut state, reply)).await;
        }
        drop(crate::update::update(&mut state, reply));
        assert!(catalogue_bootstrap::error(&state).is_some());
        assert!(matches!(
            state.domains.library.state.load_state,
            crate::domains::library::LibrariesLoadState::Failed { .. }
        ));
        server.list_available.store(true, Ordering::SeqCst);
        state
            .api_service
            .publish_content_access(state.content_access.clone());
        let passive = startup_outputs(crate::update::update(
            &mut state,
            DomainMessage::NoOp,
        ))
        .await;
        assert!(passive.iter().all(|message| !matches!(
            message,
            DomainMessage::LibraryStartup(_)
        )));
        let refresh = DomainMessage::Library(LibraryMessage::LoadLibraries);
        let list =
            startup_reply(crate::update::update(&mut state, refresh)).await;
        let metadata =
            startup_reply(crate::update::update(&mut state, list)).await;
        drop(crate::update::update(&mut state, metadata));
        assert!(catalogue_bootstrap::error(&state).is_none());
        assert!(state.domains.library.state.repo_accessor.is_initialized());
        assert_eq!(
            server
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(path, _)| path == "/api/v1/libraries")
                .count(),
            2
        );
    }
}
#[tokio::test]
async fn startup_capability_completion_rejects_native_session_replacement_and_retries()
 {
    let (mut state, _server, _) = fixture().await;
    let client = replacement_client(&state).await;
    state.api_service =
        Arc::new(ApiClientAdapter::new(Arc::new(client.clone())));
    let reply = output(card_summaries::reconcile(&mut state)).await;
    client.set_token(None).await;
    drop(crate::update::update(&mut state, reply));
    assert_eq!(card_summaries::support(&state), None);
    assert!(card_summaries::capability_error(&state).is_some());
    let replacement = replacement_client(&state).await;
    state.api_service = Arc::new(ApiClientAdapter::new(Arc::new(replacement)));
    let retried = startup_outputs(crate::update::update(
        &mut state,
        DomainMessage::Ui(
            LibraryUiMessage::CatalogueBootstrap(
                catalogue_bootstrap::Message::Retry,
            )
            .into(),
        ),
    ))
    .await;
    let capabilities = retried
        .into_iter()
        .find(|message| {
            matches!(
                message,
                DomainMessage::Ui(UiMessage::Library(
                    LibraryUiMessage::CardSummaries(
                        card_summaries::Message::CapabilitiesLoaded(..)
                    )
                ))
            )
        })
        .expect("capability retry under replacement session");
    drop(crate::update::update(&mut state, capabilities));
    assert_eq!(card_summaries::support(&state), Some(true));
}

#[tokio::test]
async fn unsupported_poster_mode_starts_rich_preparation_and_failed_payloads_do_not_claim_readiness()
 {
    let (mut state, server, libraries) = fixture().await;
    server.supported.store(false, Ordering::SeqCst);
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    assert_no_rich(&server.calls);
    library_surface::retained_mut(&mut state).preferences.browse =
        ViewMode::Posters;
    let message = output(catalogue_bootstrap::reconcile(&mut state)).await;
    drop(apply(&mut state, message));
    assert!(
        server
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|(p, _)| p.contains("batch"))
    );
    assert!(!catalogue_bootstrap::rich_ready(&state));
    assert!(catalogue_bootstrap::error(&state).is_some());
}

#[tokio::test]
async fn preparing_keeps_loading_until_verified_index_and_stops_retry_after_route_departure()
 {
    let (mut state, server, libraries) = fixture().await;
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    server.preparing.store(true, Ordering::SeqCst);
    let completion = output(reconcile(&mut state)).await;
    let retry = apply(&mut state, completion).task;
    assert!(applied(&state).is_none());
    assert!(pending_request(&state).is_some());
    assert!(retained(&state).error.is_none());
    let wake = output(retry).await;
    state.domains.ui.state.scope = Scope::Home;
    drop(apply(&mut state, wake));
    assert!(pending_request(&state).is_none());
    assert_eq!(
        server
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _)| p.ends_with("indices/all"))
            .count(),
        1
    );
    state.domains.ui.state.scope = Scope::BrowseAll;
    let completion = output(reconcile(&mut state)).await;
    drop(apply(&mut state, completion));
    assert!(applied(&state).is_some());
    assert!(pending_request(&state).is_none());
    assert_no_rich(&server.calls);
}
#[tokio::test]
async fn repeated_observed_preparing_has_a_finite_retry_budget_without_publishing_results()
 {
    let (mut state, server, libraries) = fixture().await;
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    server.preparing.store(true, Ordering::SeqCst);
    let DomainMessage::Ui(UiMessage::Library(
        LibraryUiMessage::AllLibrariesLoaded(request, authority, Err(error)),
    )) = output(reconcile(&mut state)).await
    else {
        panic!("expected structured preparing response")
    };
    assert!(matches!(
        error,
        ferrex_player_api::catalog_indices::IndexReadError::Preparing { .. }
    ));
    for _ in 0..super::super::index_retry::MAX_RETRIES {
        drop(loaded(
            &mut state,
            request,
            authority.clone(),
            Err(error.clone()),
        ));
        assert!(applied(&state).is_none());
        assert!(pending_request(&state).is_some());
    }
    drop(loaded(&mut state, request, authority, Err(error)));
    assert!(pending_request(&state).is_none());
    assert!(retained(&state).error.is_some());
    assert_no_rich(&server.calls);
}

#[tokio::test]
async fn cold_series_wide_reads_no_rich_data_until_clicked_series_details_prepares_its_bundle()
 {
    let (mut state, server, libraries) = fixture().await;
    let id = libraries[2].id;
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    state.domains.ui.state.scope = Scope::Library(id);
    state.tab_manager.set_active_tab(TabId::Library(id));
    let message = output(scoped_indices::reconcile(&mut state)).await;
    drop(apply(&mut state, message));
    // The normal Browse control reducer must keep a Series query bound to this
    // library through sort/filter reads, without using the rich catalogue.
    use crate::domains::ui::views::browse_controls::{
        self, Message as Control,
    };
    use ferrex_core::player_prelude::{SortBy, SortOrder, UiGenre};
    for (action, expected) in [
        (
            LibraryUiMessage::SetSortBy(SortBy::Rating),
            SortOrder::Descending,
        ),
        (
            LibraryUiMessage::SetSortOrder(SortOrder::Ascending),
            SortOrder::Ascending,
        ),
    ] {
        let message = output(
            browse_controls::update(
                &mut state,
                Control::Pick(Box::new(action)),
            )
            .task,
        )
        .await;
        drop(apply(&mut state, message));
        assert_eq!(state.domains.ui.state.sort_by, SortBy::Rating);
        assert_eq!(state.domains.ui.state.sort_order, expected);
        drop(library_ui::update_library_ui(
            &mut state,
            LibraryUiMessage::SetSortBy(SortBy::Rating),
        ));
        assert_eq!(state.domains.ui.state.sort_order, expected);
        let TabState::Library(tab) = state.tab_manager.active_tab() else {
            panic!("Series control owner")
        };
        assert!(
            tab.query.error.is_none(),
            "Series sort response: {:?}",
            tab.query.error
        );
    }
    drop(library_ui::update_library_ui(
        &mut state,
        LibraryUiMessage::ToggleFilterGenre(UiGenre::SciFiFantasy),
    ));
    let message = output(
        library_ui::update_library_ui(
            &mut state,
            LibraryUiMessage::ApplyFilters,
        )
        .task,
    )
    .await;
    drop(apply(&mut state, message));
    let capture =
        super::super::query_state::capture_browse_save(&state).unwrap();
    let ferrex_player_api::collection_authoring::BrowseCollectionInput::Expression { query } = capture.input else { panic!("Series controls retain their accepted query") };
    assert_eq!(query.filters.library_ids, vec![id.0]);
    assert_eq!(
        query.filters.media_type,
        Some(ferrex_core::player_prelude::MediaTypeFilter::Series)
    );
    assert_eq!(query.filters.genres, vec!["sci-fi & fantasy"]);
    assert_eq!(query.sort.primary, SortBy::Rating);
    assert_eq!(query.sort.order, SortOrder::Ascending);
    let requests = server.calls.lock().unwrap();
    let request = requests
        .iter()
        .rev()
        .find(|(path, _)| path == "/api/v1/libraries/indices/all")
        .unwrap();
    let request: AllLibraryIndicesRequest =
        serde_json::from_value(request.1.clone()).unwrap();
    assert_eq!(request.library_id, Some(id));
    assert_eq!(request.filters.genres, vec!["Sci-Fi & Fantasy"]);
    drop(requests);
    let message = output(card_summaries::ensure_browse(&mut state)).await;
    drop(apply(&mut state, message));
    assert_no_rich(&server.calls);
    let key = scoped_indices::keys(&state, id).unwrap()[0];
    assert!(matches!(key.media_id, MediaID::Series(_)));
    let message = output(
        browse_actions::update(
            &mut state,
            browse_actions::Message::Start(
                key,
                browse_actions::Action::Details,
            ),
        )
        .task,
    )
    .await;
    drop(apply(&mut state, message));
    let MediaID::Series(series) = key.media_id else {
        unreachable!()
    };
    assert!(
        matches!(state.domains.ui.state.view,ViewState::SeriesDetail{series_id,..} if series_id==series)
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .repo_accessor
            .get_series_seasons(&series)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        server
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _)| p.contains("/series-bundles/"))
            .count(),
        1
    );
    assert_eq!(
        server
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _)| p.ends_with("references:resolve"))
            .map(|(_, v)| v["media_ids"].as_array().unwrap().len())
            .collect::<Vec<_>>(),
        vec![1]
    );
    assert!(!catalogue_bootstrap::rich_ready(&state));
}

#[tokio::test]
async fn canonical_consumers_and_explicit_unsupported_compatibility_prepare_complete_overlays()
 {
    for consumer in [
        "channels",
        "all-posters",
        "library-posters",
        "unsupported-wide",
    ] {
        let (mut state, server, libraries) = fixture().await;
        let id = libraries[0].id;
        if consumer != "channels" {
            server.supported.store(false, Ordering::SeqCst);
        }
        metadata(&mut state, libraries).await;
        capabilities(&mut state).await;
        assert_no_rich(&server.calls);
        server.rich.store(true, Ordering::SeqCst);
        match consumer {
            "channels" => {
                state.domains.ui.state.view = ViewState::Channels;
                let idle = catalogue_bootstrap::reconcile(&mut state);
                assert!(startup_outputs(idle).await.is_empty());
                assert_no_rich(&server.calls);
                state.domains.ui.state.channels.personal_finite = true;
            }
            "all-posters" => {
                library_surface::retained_mut(&mut state).preferences.browse =
                    ViewMode::Posters
            }
            "library-posters" => {
                state.domains.ui.state.scope = Scope::Library(id);
                state.tab_manager.set_active_tab(TabId::Library(id));
                library_surface::retained_mut(&mut state).preferences.browse =
                    ViewMode::Posters;
            }
            "unsupported-wide" => {
                assert_eq!(card_summaries::support(&state), Some(false))
            }
            _ => unreachable!(),
        }
        assert!(!catalogue_bootstrap::poster_ready(&state));
        let completion =
            output(catalogue_bootstrap::reconcile(&mut state)).await;
        drop(apply(&mut state, completion));
        assert!(
            catalogue_bootstrap::rich_ready(&state),
            "{consumer}: {:?}",
            catalogue_bootstrap::error(&state)
        );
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
        assert!(
            snapshot
                .records
                .iter()
                .any(|r| matches!(r.media, Media::Movie(_)))
        );
        assert!(
            snapshot
                .records
                .iter()
                .any(|r| matches!(r.media, Media::Series(_)))
        );
        assert_eq!(
            server
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(p, _)| p.ends_with("/movie-batches")
                    || p.ends_with("/series-bundles"))
                .count(),
            3
        );
        assert!(
            iced_runtime::task::into_stream(catalogue_bootstrap::reconcile(
                &mut state
            ))
            .is_none()
        );
    }
}

#[tokio::test]
async fn queued_browse_action_cannot_navigate_or_install_after_mode_change() {
    let (mut state, server, libraries) = fixture().await;
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    let completion = output(reconcile(&mut state)).await;
    drop(apply(&mut state, completion));
    let key = applied(&state).unwrap().index.movies[0];
    let completion = output(
        browse_actions::update(
            &mut state,
            browse_actions::Message::Start(
                key,
                browse_actions::Action::Details,
            ),
        )
        .task,
    )
    .await;
    library_surface::retained_mut(&mut state).preferences.browse =
        ViewMode::Posters;
    drop(apply(&mut state, completion));
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    assert!(
        state
            .domains
            .ui
            .state
            .repo_accessor
            .get_movie_yoke(&ferrex_core::player_prelude::MovieID(
                *key.media_id.as_uuid()
            ))
            .is_err()
    );
    assert_eq!(
        server
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _)| p.ends_with("references:resolve"))
            .count(),
        1
    );
}

async fn bulk_cold_entry() -> (State, HttpFixture, library_surface::MediaKey) {
    let (mut state, server, libraries) = fixture_with_movies(0).await;
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    let loaded = output(reconcile(&mut state)).await;
    drop(apply(&mut state, loaded));
    let key = applied(&state).unwrap().index.series[0];
    assert!(
        !state
            .domains
            .ui
            .state
            .repo_accessor
            .is_series_backed_by_bundle(&ferrex_model::SeriesID(
                *key.media_id.as_uuid()
            ))
            .unwrap_or(false)
    );
    state
        .companion_api
        .set_token(Some(AuthToken {
            access_token: "bulk-selected-fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: Some(state.content_access.as_ref().unwrap().account_id),
            scope: Default::default(),
        }))
        .await;
    use crate::domains::ui::bulk_watch::{self, Message};
    drop(bulk_watch::update(
        &mut state,
        Message::Modifiers(iced::keyboard::Modifiers::CTRL),
    ));
    drop(bulk_watch::update(
        &mut state,
        Message::Select(key.media_id),
    ));
    server.calls.lock().unwrap().clear();
    (state, server, key)
}
fn apply_bulk(
    state: &mut State,
    message: DomainMessage,
) -> crate::common::messages::DomainUpdateResult {
    let DomainMessage::Ui(UiMessage::BulkWatch(message)) = message else {
        panic!("bulk completion required")
    };
    crate::domains::ui::bulk_watch::update(state, message)
}
#[tokio::test]
async fn bulk_selection_cold_series_resolves_only_selected_metadata_and_confirms_deduplicated_regular_episodes()
 {
    use crate::domains::ui::bulk_watch::{self, Message};
    let (mut state, server, key) = bulk_cold_entry().await;
    server.bulk_episode_count.store(1, Ordering::SeqCst);
    let task =
        bulk_watch::update(&mut state, Message::MarkSelection(false)).task;
    let resolved = output(task).await;
    let DomainMessage::Ui(UiMessage::BulkWatch(Message::SelectionResolved(
        _,
        _,
        _,
        false,
        Ok(ids),
    ))) = &resolved
    else {
        panic!("selected Series must expand completely")
    };
    assert_eq!(
        ids.len(),
        1,
        "duplicate and Specials excluded before preview"
    );
    let episode = ids[0];
    let preview = output(apply_bulk(&mut state, resolved).task).await;
    assert!(
        matches!(&preview,DomainMessage::Ui(UiMessage::BulkWatch(Message::Preview(_,_,Ok(value)))) if value.resolved==1)
    );
    drop(apply_bulk(&mut state, preview));
    assert!(
        server
            .calls
            .lock()
            .unwrap()
            .iter()
            .all(|(path, _)| path.split('?').next()
                != Some("/api/v1/watch/bulk"))
    );
    let applied =
        output(bulk_watch::update(&mut state, Message::Confirm).task).await;
    drop(apply_bulk(&mut state, applied));
    let calls = server.calls.lock().unwrap();
    let refs = calls
        .iter()
        .filter(|(path, _)| path.ends_with("references:resolve"))
        .collect::<Vec<_>>();
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].1["media_ids"], serde_json::json!([key.media_id]));
    assert_eq!(
        calls
            .iter()
            .filter(|(path, _)| path.contains("/series-bundles/"))
            .count(),
        1
    );
    assert!(
        calls
            .iter()
            .all(|(path, _)| !path.ends_with("/series-bundles")
                && !path.contains("movie-batches"))
    );
    let write = &calls
        .iter()
        .find(|(path, _)| path.split('?').next() == Some("/api/v1/watch/bulk"))
        .unwrap()
        .1;
    assert_eq!(
        write["scope"],
        serde_json::json!({"kind":"items","ids":[episode]})
    );
    assert_eq!(write["expected_resolved"], 1);
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
}
#[tokio::test]
async fn bulk_selection_cold_series_rejects_more_than_five_hundred_before_preview()
 {
    use crate::domains::ui::bulk_watch::{self, Message};
    let (mut state, server, _) = bulk_cold_entry().await;
    server.bulk_episode_count.store(501, Ordering::SeqCst);
    let resolved = output(
        bulk_watch::update(&mut state, Message::MarkSelection(true)).task,
    )
    .await;
    assert!(
        matches!(&resolved,DomainMessage::Ui(UiMessage::BulkWatch(Message::SelectionResolved(_,_,_,_,Err(error)))) if error.contains("500"))
    );
    let outcome = apply_bulk(&mut state, resolved);
    assert!(iced_runtime::task::into_stream(outcome.task).is_none());
    assert!(
        server
            .calls
            .lock()
            .unwrap()
            .iter()
            .all(|(path, _)| !path.contains("/watch/bulk"))
    );
}
#[tokio::test]
async fn bulk_selection_queued_resolution_cannot_retarget_a_reselected_series_or_retired_account()
 {
    use crate::domains::ui::bulk_watch::{self, Message};
    for retire in [false, true] {
        let (mut state, server, key) = bulk_cold_entry().await;
        server.bulk_episode_count.store(1, Ordering::SeqCst);
        let resolved = output(
            bulk_watch::update(&mut state, Message::MarkSelection(true)).task,
        )
        .await;
        if retire {
            crate::connection::testing::unbind(&mut state);
        } else {
            drop(bulk_watch::update(&mut state, Message::Clear));
            drop(bulk_watch::update(
                &mut state,
                Message::Select(key.media_id),
            ));
        }
        let outcome = apply_bulk(&mut state, resolved);
        assert!(iced_runtime::task::into_stream(outcome.task).is_none());
        drop(bulk_watch::update(&mut state, Message::Confirm));
        assert!(
            server
                .calls
                .lock()
                .unwrap()
                .iter()
                .all(|(path, _)| !path.contains("/watch/bulk"))
        );
    }
}

#[tokio::test]
async fn bulk_selection_reuses_a_valid_retained_series_bundle_without_rich_reads()
 {
    use crate::domains::ui::bulk_watch::{self, Message};
    let (mut state, server, key) = bulk_cold_entry().await;
    let MediaID::Series(series_id) = key.media_id else {
        unreachable!()
    };
    let series =
        series(key.library_id, (series_id.0.as_u128() - 10_000) as u64);
    let bytes =
        rkyv::to_bytes::<rkyv::rancor::Error>(&series_bundle(&series)).unwrap();
    state
        .domains
        .library
        .state
        .repo_accessor
        .install_series_bundle(key.library_id, series_id, bytes)
        .unwrap();
    let resolved = output(
        bulk_watch::update(&mut state, Message::MarkSelection(true)).task,
    )
    .await;
    assert!(
        matches!(&resolved,DomainMessage::Ui(UiMessage::BulkWatch(Message::SelectionResolved(_,_,_,_,Ok(ids)))) if ids.len()==1)
    );
    let preview = output(apply_bulk(&mut state, resolved).task).await;
    drop(apply_bulk(&mut state, preview));
    assert!(
        server
            .calls
            .lock()
            .unwrap()
            .iter()
            .all(|(path, _)| !path.contains("references:resolve")
                && !path.contains("series-bundles"))
    );
}

/// Same local service, catalog and action on both modes. Setup has published
/// metadata and capabilities, but no index, title, image or archive is cached.
#[tokio::test]
#[ignore = "explicit Browse first-window and first-action profile"]
async fn first_display_profile_browse() {
    use std::time::Instant;
    for mode in [ViewMode::Posters, ViewMode::Wide] {
        for run in 0..7 {
            // Alternate order to put both contracts under the same host load.
            let mut contracts = [Prefix::Legacy, Prefix::Inline];
            if run % 2 == 1 {
                contracts.reverse();
            }
            for contract in contracts {
                let (mut state, server, libraries) =
                    fixture_with_metadata(4000, 2, 1024).await;
                metadata(&mut state, libraries).await;
                capabilities(&mut state).await;
                library_surface::retained_mut(&mut state).preferences.browse =
                    mode;
                *server.first_cards.lock().unwrap() = contract;
                server.rich.store(true, Ordering::SeqCst);
                server.calls.lock().unwrap().clear();
                server.body_bytes.store(0, Ordering::Relaxed);
                let start = Instant::now();
                let mut reducer_us = 0;
                for _ in 0..4 {
                    let tasks = Task::batch([
                        catalogue_bootstrap::reconcile(&mut state),
                        card_summaries::ensure_browse(&mut state),
                        reconcile(&mut state),
                    ]);
                    let responses = startup_outputs(tasks).await;
                    if responses.is_empty() {
                        break;
                    }
                    let before = Instant::now();
                    for message in responses {
                        drop(apply(&mut state, message));
                    }
                    reducer_us += before.elapsed().as_micros();
                    if applied(&state).is_some_and(|index| {
                        let first = index.index.movies[0];
                        card_summaries::lookup(
                            &state,
                            first.media_id,
                            Some(first.library_id),
                        )
                        .is_some_and(|card| card.summary.is_some())
                    }) {
                        break;
                    }
                }
                let ready_ms = start.elapsed().as_secs_f64() * 1000.;
                let key = applied(&state).unwrap().index.movies[0];
                assert!(
                    card_summaries::lookup(
                        &state,
                        key.media_id,
                        Some(key.library_id)
                    )
                    .unwrap()
                    .summary
                    .is_some()
                );
                let bytes = server.body_bytes.load(Ordering::Relaxed);
                let (calls, archives) = {
                    let requests = server.calls.lock().unwrap();
                    (
                        requests.len(),
                        requests
                            .iter()
                            .filter(|(path, _)| {
                                path.ends_with("/movie-batches")
                                    || path.ends_with("/series-bundles")
                            })
                            .count(),
                    )
                };
                assert_eq!(archives, 0);
                assert_eq!(
                    calls,
                    match contract {
                        Prefix::Inline => 1,
                        _ => 2,
                    }
                );
                let start = Instant::now();
                let task = browse_actions::update(
                    &mut state,
                    browse_actions::Message::Start(
                        key,
                        browse_actions::Action::Details,
                    ),
                )
                .task;
                if !matches!(
                    state.domains.ui.state.view,
                    ViewState::MovieDetail { .. }
                ) {
                    let message = output(task).await;
                    drop(apply(&mut state, message));
                }
                assert!(matches!(
                    state.domains.ui.state.view,
                    ViewState::MovieDetail { .. }
                ));
                println!(
                    "FIRST_DISPLAY browse {mode:?} run={run} data_ms={ready_ms:.2} reducer_us={reducer_us} requests={calls} archives={archives} bytes={bytes} details_ms={:.2} details_bytes={} contract={contract:?}",
                    start.elapsed().as_secs_f64() * 1000.,
                    server.body_bytes.load(Ordering::Relaxed) - bytes
                );
            }
        }
    }
}

/// Count actionable titles in the native poster tree. Both the passive grid
/// and the first Details operation use real server-index and summary receipts.
#[tokio::test]
#[ignore = "explicit desktop Browse layout profile, requires a headless renderer"]
async fn first_display_profile_indexed_controls() {
    use crate::domains::ui::{
        home_rows::runtime::layout::tests::headless_renderer,
        views::{library::view_library, library_surface::SurfaceId},
        widgets::keyboard_action::NativeAction,
    };
    use iced::advanced::widget::Operation;
    struct Details(Vec<MediaKey>);
    impl Operation for Details {
        fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
            f(self);
        }
        fn custom(
            &mut self,
            _: Option<&iced::widget::Id>,
            bounds: iced::Rectangle,
            control: &mut dyn std::any::Any,
        ) {
            if let Some(NativeAction {
                message:
                    UiMessage::Library(LibraryUiMessage::BrowseAction(
                        browse_actions::Message::Start(
                            key,
                            browse_actions::Action::Details,
                        ),
                    )),
                ..
            }) = control.downcast_ref::<NativeAction<UiMessage>>()
            {
                assert!(bounds.width > 0. && bounds.height > 0.);
                self.0.push(*key);
            }
        }
    }
    let mut renderer = headless_renderer();
    for scoped in [false, true] {
        let (mut state, server, libraries) = Box::pin(fixture()).await;
        let library = libraries[0].id;
        metadata(&mut state, libraries).await;
        capabilities(&mut state).await;
        state.interface_mode = crate::state::InterfaceMode::Desktop;
        crate::infra::service_registry::init_registry(
            state.image_service.clone(),
        );
        let surface = if scoped {
            state.domains.ui.state.scope = Scope::Library(library);
            state.tab_manager.set_active_tab(TabId::Library(library));
            SurfaceId::Library(library)
        } else {
            SurfaceId::BrowseAll
        };
        let retained = library_surface::retained_mut(&mut state);
        retained.preferences.set(surface, ViewMode::Posters);
        retained.surface_mut(surface).viewport_height = 900.;
        let start = std::time::Instant::now();
        let task = if scoped {
            scoped_indices::reconcile(&mut state)
        } else {
            reconcile(&mut state)
        };
        let index = output(task).await;
        drop(apply(&mut state, index));
        let first = if scoped {
            scoped_indices::keys(&state, library).unwrap()[0]
        } else {
            applied(&state).unwrap().index.movies[0]
        };
        let summary = output(card_summaries::ensure_browse(&mut state)).await;
        drop(apply(&mut state, summary));
        let mut ui = iced_runtime::UserInterface::build(
            view_library(&state),
            state.window_size,
            iced_runtime::user_interface::Cache::default(),
            &mut renderer,
        );
        let mut controls = Details(Vec::new());
        ui.operate(&mut renderer, &mut controls);
        drop(ui);
        assert!(
            controls.0.contains(&first),
            "first authorized poster has an actionable caption"
        );
        assert_no_rich(&server.calls);
        println!(
            "FIRST_DISPLAY browse_tree scoped={} controls={} elapsed_us={}",
            u8::from(scoped),
            controls.0.len(),
            start.elapsed().as_micros()
        );
        let open = browse_actions::update(
            &mut state,
            browse_actions::Message::Start(
                first,
                browse_actions::Action::Details,
            ),
        )
        .task;
        let result = output(open).await;
        drop(apply(&mut state, result));
        assert!(
            matches!(state.domains.ui.state.view,ViewState::MovieDetail{movie_id,..} if MediaID::Movie(movie_id)==first.media_id)
        );
        assert!(!catalogue_bootstrap::rich_ready(&state));
    }
}

/// Render comparison for the ordinary library picker and measured grid.
/// Keep the same signed-in index and card responses as the cold-load tests.
pub(crate) async fn movie_grid_sample(mode: ViewMode) -> Box<State> {
    let (mut state, server, libraries) = fixture().await;
    let id = libraries[0].id;
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    *server.first_cards.lock().unwrap() = Prefix::Inline;
    library_surface::retained_mut(&mut state).preferences.browse = mode;
    state.domains.ui.state.scope = Scope::Library(id);
    state.tab_manager.set_active_tab(TabId::Library(id));
    let task = scoped_indices::reconcile(&mut state);
    drop(apply(&mut state, output(task).await));
    assert!(!scoped_indices::keys(&state, id).unwrap().is_empty());
    Box::new(state)
}
