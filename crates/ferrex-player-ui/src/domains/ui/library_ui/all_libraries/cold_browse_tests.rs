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
struct HttpFixture {
    url: String,
    calls: Calls,
    stop: Arc<AtomicBool>,
    list_available: Arc<AtomicBool>,
    access_available: Arc<AtomicBool>,
    preparing: Arc<AtomicBool>,
    rich: Arc<AtomicBool>,
    supported: Arc<AtomicBool>,
    home_supported: Arc<AtomicBool>,
    empty_curated: Arc<AtomicBool>,
    missing_home_summaries: Arc<AtomicBool>,
    home_theme_bytes: Arc<AtomicU64>,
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
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        let list_available = Arc::new(AtomicBool::new(true));
        let serve_list = list_available.clone();
        let access_available = Arc::new(AtomicBool::new(true));
        let serve_access = access_available.clone();
        let preparing = Arc::new(AtomicBool::new(false));
        let prepare_once = preparing.clone();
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
                let (path, body) = loop {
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
                            break (path, body);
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
                    let body = rkyv::to_bytes::<rkyv::rancor::Error>(
                        &series_bundle(series),
                    )
                    .unwrap();
                    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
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
                let response = match path.as_str() {
                    "/api/v1/users/me/content-access"
                        if serve_access.load(Ordering::SeqCst) =>
                    {
                        Some(serde_json::to_value(&grant).unwrap())
                    }
                    "/api/v1/libraries/indices/capabilities" => Some(
                        serde_json::to_value(CatalogIndicesCapabilities {
                            schema_version: 1,
                            all_libraries_v1: true,
                            card_summaries_v1: supports_cards
                                .load(Ordering::SeqCst),
                            library_scoped_indices_v1: supports_cards
                                .load(Ordering::SeqCst),
                            supported_sorts: vec![SortBy::Title, SortBy::Rating],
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
                        Some(
                            serde_json::to_value(AllLibraryIndicesResponse {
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
                            })
                            .unwrap(),
                        )
                    }
                    "/api/v1/media/cards:resolve" => {
                        let req: ResolveMediaCardsRequest =
                            serde_json::from_value(body).unwrap();
                        let items = req.media_ids.into_iter().map(|id| { let media = movies.iter().find(|m| m.media_id() == id).unwrap(); ResolvedMediaCard { media_id: id, library_id: Some(owner(media)), summary: Some(MediaCardSummary { title: format!("Distinct summary {id}"), year: Some(2026), synopsis: Some(format!("Unique synopsis for {id}: 東京 and Unicode retain native shaping.")), poster_iid: Some(Uuid::from_u128(80)), backdrop_iid: Some(Uuid::from_u128(81)), theme_color: None, available_seasons: None, number_of_seasons: None, }) } }).collect();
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
                        (
                            200,
                            serde_json::to_vec(&ApiResponse::success(value))
                                .unwrap(),
                        )
                    },
                );
                write!(socket,"HTTP/1.1 {status} Result\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
                let _ = socket.write_all(&body);
            }
        });
        Self {
            url,
            calls,
            stop,
            list_available,
            access_available,
            thread: Some(thread),
            preparing,
            rich,
            supported,
            home_supported,
            empty_curated,
            missing_home_summaries,
            home_theme_bytes,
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
            Media::Movie(Box::new(movie_reference(
                libraries[i as usize % movie_library_count].id,
                MovieBatchId::new(1).unwrap(),
                i,
            )))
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
    state.content_access = Some(grant);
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
#[tokio::test]
async fn cold_all_wide_has_only_metadata_index_and_bounded_summary_reads_before_clicked_details()
 {
    let (mut state, server, libraries) = fixture().await;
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
async fn cold_individual_wide_uses_scoped_order_and_accepted_save_query_without_full_catalogue()
 {
    let (mut state, server, libraries) = fixture().await;
    let id = libraries[0].id;
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    state.domains.ui.state.scope = Scope::Library(id);
    state.tab_manager.set_active_tab(TabId::Library(id));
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
#[tokio::test]
async fn initial_verification_between_bootstrap_callbacks_does_not_strand_posters()
 {
    use crate::{
        common::messages::CrossDomainEvent, domains::library::startup,
    };
    let (mut state, server, _) = fixture().await;
    let grant = state.content_access.take().unwrap();
    library_surface::retained_mut(&mut state).preference_load =
        library_surface::PreferenceLoadState::Idle;
    let initial = crate::update::update(
        &mut state,
        DomainMessage::Library(
            crate::domains::library::messages::LibraryMessage::LoadLibraries,
        ),
    );
    let initial = startup_outputs(initial).await;
    assert!(initial.iter().all(|message| !matches!(
        startup_inner(message),
        DomainMessage::LibraryStartup(
            startup::Message::LibrariesLoaded { .. }
                | startup::Message::Loaded { .. }
        )
    )));
    assert!(
        server
            .calls
            .lock()
            .unwrap()
            .iter()
            .all(|(path, _)| path != "/api/v1/libraries"
                && !path.contains("/content-access"))
    );
    let capability_request = card_summaries::pending_capabilities(&state).unwrap();
    let session = startup::SessionScope::capture(&state).unwrap();
    let verified = crate::update::update(
        &mut state,
        DomainMessage::Event(CrossDomainEvent::ContentAccessChecked {
            session,
            snapshot: Some(grant),
            unreachable: false,
        }),
    );
    let mut pending = startup_outputs(verified).await;
    assert_eq!(card_summaries::pending_capabilities(&state), Some(capability_request), "the initial grant did not replace the pending capability request");
    assert!(
        initial.iter().all(|message| !matches!(
            message,
            DomainMessage::ContentScoped { .. }
        )),
        "preference/capability completion scopes do not depend on their UI trigger"
    );
    for old in initial {
        drop(crate::update::update(&mut state, old));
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
        "initial verification must not lose the pending preference completion"
    );
    assert_eq!(card_summaries::support(&state), Some(true));
    assert!(catalogue_bootstrap::poster_ready(&state), "{:?}", catalogue_bootstrap::error(&state));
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
    use crate::{
        common::messages::CrossDomainEvent,
        domains::library::{messages::LibraryMessage, startup},
    };
    for metadata_pending in [false, true] {
        let (mut state, _server, _) = fixture().await;
        let grant = state.content_access.clone().unwrap();
        let old_session = startup::SessionScope::capture(&state).unwrap();
        let mut old = startup_reply(crate::update::update(
            &mut state,
            DomainMessage::Library(LibraryMessage::LoadLibraries),
        ))
        .await;
        if metadata_pending {
            old = startup_reply(crate::update::update(&mut state, old)).await;
        }
        let client = replacement_client(&state).await;
        state.api_service = Arc::new(ApiClientAdapter::new(Arc::new(client)));
        drop(crate::update::update(&mut state, DomainMessage::NoOp));
        assert!(state.content_access.is_none());
        drop(crate::update::update(
            &mut state,
            DomainMessage::Event(CrossDomainEvent::ContentAccessChecked {
                session: old_session.clone(),
                snapshot: Some(grant.clone()),
                unreachable: false,
            }),
        ));
        assert!(
            state.content_access.is_none(),
            "old API's verification cannot release startup"
        );
        let current = startup::SessionScope::capture(&state).unwrap();
        let fresh = startup_reply(crate::update::update(
            &mut state,
            DomainMessage::Event(CrossDomainEvent::ContentAccessChecked {
                session: current,
                snapshot: Some(grant.clone()),
                unreachable: false,
            }),
        ))
        .await;
        drop(crate::update::update(&mut state, old));
        assert!(!state.domains.library.state.repo_accessor.is_initialized());
        // An obsolete result did not clear the fresh list request.
        let fresh_metadata =
            startup_reply(crate::update::update(&mut state, fresh)).await;
        drop(crate::update::update(&mut state, fresh_metadata));
        assert!(state.domains.library.state.repo_accessor.is_initialized());
        drop(crate::update::update(
            &mut state,
            DomainMessage::Event(CrossDomainEvent::UserLoggedOut),
        ));
        assert!(!state.domains.library.state.repo_accessor.is_initialized());
        assert!(card_summaries::pending_capabilities(&state).is_none());
        assert!(card_summaries::has_no_published_data(&state));
        drop(crate::update::update(
            &mut state,
            DomainMessage::Event(CrossDomainEvent::ContentAccessChecked {
                session: old_session,
                snapshot: Some(grant),
                unreachable: false,
            }),
        ));
        assert!(state.content_access.is_none());
    }
    // A second login on the same account and API also changes the session fence.
    let (mut state, _server, _) = fixture().await;
    let grant = state.content_access.clone().unwrap();
    let old_session = startup::SessionScope::capture(&state).unwrap();
    drop(crate::update::update(
        &mut state,
        DomainMessage::Event(CrossDomainEvent::AuthenticationComplete),
    ));
    assert_ne!(
        startup::SessionScope::capture(&state),
        Some(old_session.clone())
    );
    assert!(state.content_access.is_none());
    drop(crate::update::update(
        &mut state,
        DomainMessage::Event(CrossDomainEvent::ContentAccessChecked {
            session: old_session,
            snapshot: Some(grant),
            unreachable: false,
        }),
    ));
    assert!(state.content_access.is_none());
}
#[tokio::test]
async fn startup_renewal_preserves_pending_but_revocation_and_expiry_cancel_it()
{
    use crate::{
        common::messages::CrossDomainEvent,
        domains::library::{messages::LibraryMessage, startup},
    };
    let (mut state, _server, _) = fixture().await;
    let list = startup_reply(crate::update::update(
        &mut state,
        DomainMessage::Library(LibraryMessage::LoadLibraries),
    ))
    .await;
    let session = startup::SessionScope::capture(&state).unwrap();
    let mut renewed = state.content_access.clone().unwrap();
    renewed.verified_at = chrono::Utc::now();
    renewed.expires_at += chrono::Duration::minutes(1);
    let outputs = startup_outputs(crate::update::update(
        &mut state,
        DomainMessage::Event(CrossDomainEvent::ContentAccessChecked {
            session: session.clone(),
            snapshot: Some(renewed.clone()),
            unreachable: false,
        }),
    ))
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
    let fresh_list = startup_reply(crate::update::update(
        &mut state,
        DomainMessage::Event(CrossDomainEvent::ContentAccessChecked {
            session,
            snapshot: Some(revoked),
            unreachable: false,
        }),
    ))
    .await;
    drop(crate::update::update(&mut state, old_metadata));
    assert!(!state.domains.library.state.repo_accessor.is_initialized());
    assert!(card_summaries::has_no_published_data(&state));
    let fresh_metadata =
        startup_reply(crate::update::update(&mut state, fresh_list)).await;
    // The fixture still returns the original grant: strict installation rejects it.
    drop(crate::update::update(&mut state, fresh_metadata));
    assert!(!state.domains.library.state.repo_accessor.is_initialized());
    assert!(catalogue_bootstrap::error(&state).is_some());
    state.content_access.as_mut().unwrap().expires_at =
        chrono::Utc::now() - chrono::Duration::seconds(1);
    drop(crate::update::update(
        &mut state,
        DomainMessage::Event(CrossDomainEvent::ContentAccessExpiryCheck),
    ));
    assert!(state.content_access.is_none());
    assert!(card_summaries::has_no_published_data(&state));
}
#[tokio::test]
async fn startup_explicit_refresh_retries_failed_list_and_metadata_without_automatic_retry()
 {
    use crate::{
        common::messages::CrossDomainEvent,
        domains::library::messages::LibraryMessage,
    };
    for list_failure in [true, false] {
        let (mut state, server, _) = fixture().await;
        if list_failure {
            server.list_available.store(false, Ordering::SeqCst);
        } else {
            server.access_available.store(false, Ordering::SeqCst);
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
        server.access_available.store(true, Ordering::SeqCst);
        let passive = startup_outputs(crate::update::update(
            &mut state,
            DomainMessage::NoOp,
        ))
        .await;
        assert!(passive.iter().all(|message| !matches!(
            message,
            DomainMessage::LibraryStartup(_)
        )));
        // Exercise the existing RequestLibraryRefresh → LoadLibraries route.
        let refresh = startup_outputs(crate::update::update(
            &mut state,
            DomainMessage::Event(CrossDomainEvent::RequestLibraryRefresh),
        ))
        .await
        .into_iter()
        .find(|message| {
            matches!(
                message,
                DomainMessage::Library(LibraryMessage::LoadLibraries)
            )
        })
        .expect("ordinary explicit refresh command");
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
async fn explicit_poster_mode_starts_rich_preparation_and_failed_payloads_do_not_claim_readiness()
 {
    let (mut state, server, libraries) = fixture().await;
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
    for action in [
        LibraryUiMessage::SetSortBy(SortBy::Rating),
        LibraryUiMessage::ToggleSortOrder,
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
    assert_eq!(query.sort.order, SortOrder::Descending);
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
        if consumer == "unsupported-wide" {
            server.supported.store(false, Ordering::SeqCst);
        }
        metadata(&mut state, libraries).await;
        capabilities(&mut state).await;
        assert_no_rich(&server.calls);
        server.rich.store(true, Ordering::SeqCst);
        match consumer {
            "channels" => state.domains.ui.state.view = ViewState::Channels,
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

#[tokio::test]
async fn cold_desktop_home_unknown_and_unsupported_never_prepare_rich_fallback()
{
    use crate::domains::ui::home_rows::runtime;
    for supported in [false, true] {
        let (mut state, server, libraries) = fixture().await;
        server.supported.store(supported, Ordering::SeqCst);
        metadata(&mut state, libraries).await;
        state.domains.ui.state.scope = Scope::Home;
        state.tab_manager.set_active_tab(TabId::Home);
        assert!(runtime::managed(&state));
        assert!(
            iced_runtime::task::into_stream(catalogue_bootstrap::reconcile(
                &mut state
            ))
            .is_none()
        );
        assert!(
            iced_runtime::task::into_stream(runtime::reconcile(&mut state))
                .is_none()
        );
        capabilities(&mut state).await;
        assert_eq!(card_summaries::home_support(&state), Some(false));
        server.rich.store(true, Ordering::SeqCst);
        assert!(
            iced_runtime::task::into_stream(catalogue_bootstrap::reconcile(
                &mut state
            ))
            .is_none()
        );
        assert!(
            iced_runtime::task::into_stream(runtime::reconcile(&mut state))
                .is_none()
        );
        assert_no_rich(&server.calls);
        assert!(!catalogue_bootstrap::rich_ready(&state));
        assert!(
            state
                .domains
                .ui
                .state
                .repo_accessor
                .local_catalogue_snapshot(
                    state.content_access.as_ref().unwrap(),
                    None,
                )
                .unwrap()
                .records
                .is_empty()
        );
    }
}
#[tokio::test]
async fn cold_desktop_home_reads_counts_then_bounded_members_without_canonical_install()
 {
    use crate::domains::ui::home_rows::runtime;
    let (mut state, server, libraries) = fixture().await;
    server.home_supported.store(true, Ordering::SeqCst);
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    state.domains.ui.state.scope = Scope::Home;
    state.tab_manager.set_active_tab(TabId::Home);
    let completion = output(runtime::reconcile(&mut state)).await;
    drop(apply(&mut state, completion));
    let initial = server
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(p, _)| p.ends_with("home/rows:read"))
        .map(|(_, body)| body.clone())
        .collect::<Vec<_>>();
    assert_eq!(initial.len(), 1);
    assert!(
        initial[0]["windows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|w| w["limit"] == 0)
    );
    let completion = output(runtime::reconcile(&mut state)).await;
    drop(apply(&mut state, completion));
    let calls = server.calls.lock().unwrap();
    let home = calls
        .iter()
        .filter(|(p, _)| p.ends_with("home/rows:read"))
        .collect::<Vec<_>>();
    assert_eq!(home.len(), 2);
    let windows = home[1].1["windows"].as_array().unwrap();
    assert!(!windows.is_empty() && windows.len() <= 8);
    assert!(
        windows
            .iter()
            .map(|w| w["limit"].as_u64().unwrap())
            .sum::<u64>()
            <= 50
    );
    assert!(windows.iter().any(|w| w["limit"].as_u64().unwrap() > 0));
    assert!(!calls.iter().any(|(path, _)| path.contains("indices/all")));
    drop(calls);
    assert_no_rich(&server.calls);
    assert!(!catalogue_bootstrap::rich_ready(&state));
    assert!(runtime::controller(&state).rows.retained_members() > 0);
    assert!(runtime::controller(&state).rows.retained_members() <= 256);
    let spec = runtime::specs(&state)
        .into_iter()
        .find(|s| runtime::controller(&state).rows.loaded(&s.key).is_some())
        .unwrap();
    let loaded = runtime::controller(&state).rows.loaded(&spec.key).unwrap();
    for member in &loaded.members {
        assert!(
            state
                .domains
                .ui
                .state
                .repo_accessor
                .get(&member.card.media_id)
                .is_err()
        );
        let summary = card_summaries::lookup(
            &state,
            member.card.media_id,
            Some(member.card.library_id),
        )
        .unwrap()
        .summary
        .unwrap();
        assert_eq!(summary.theme_color.as_deref(), Some("#314159"));
    }
    assert!(
        state
            .domains
            .ui
            .state
            .repo_accessor
            .local_catalogue_snapshot(
                state.content_access.as_ref().unwrap(),
                None,
            )
            .unwrap()
            .records
            .is_empty()
    );
}

#[tokio::test]
async fn delayed_home_counts_cannot_publish_after_departure_or_authority_change()
 {
    use crate::domains::ui::home_rows::{demand::CountState, runtime};
    fn assert_unpublished(state: &State) {
        let home = runtime::controller(state);
        assert!(home.rows.has_no_published_data(), "raw Home publication");
        assert_eq!(home.rows.retained_members(), 0);
        assert!(home.rows.stamp().is_none());
        assert!(!home.actions.has_pending_read(), "stale action ownership");
        assert!(
            card_summaries::has_no_published_data(state),
            "raw summaries"
        );
        assert!(!catalogue_bootstrap::rich_ready(state));
        assert!(
            state
                .domains
                .ui
                .state
                .repo_accessor
                .local_catalogue_snapshot(
                    state.content_access.as_ref().unwrap(),
                    None,
                )
                .unwrap()
                .records
                .is_empty()
        );
    }
    for changed_authority in [false, true] {
        let (mut state, server, libraries) = fixture().await;
        server.home_supported.store(true, Ordering::SeqCst);
        metadata(&mut state, libraries).await;
        capabilities(&mut state).await;
        state.domains.ui.state.scope = Scope::Home;
        state.tab_manager.set_active_tab(TabId::Home);
        let queued = runtime::reconcile(&mut state);
        let old = runtime::controller(&state)
            .rows
            .pending_flight()
            .unwrap()
            .clone();
        assert!(!old.windows.is_empty(), "a real count read must be queued");
        assert!(old.windows.iter().all(|window| window.range.is_empty()));
        assert!(
            runtime::controller(&state).rows.retained_rows() > 0,
            "Unknown placeholders must preexist the response"
        );
        for window in &old.windows {
            assert_eq!(
                runtime::controller(&state).rows.count(&window.row),
                CountState::Unknown
            );
        }
        assert!(runtime::controller(&state).rows.current(&old));
        assert_unpublished(&state);
        if changed_authority {
            state.content_access.as_mut().unwrap().policy_revision += 1;
        } else {
            state.domains.ui.state.scope = Scope::BrowseAll;
            drop(runtime::reconcile(&mut state));
            assert!(!runtime::controller(&state).rows.current(&old));
            assert!(
                runtime::controller(&state).rows.pending_flight().is_none()
            );
        }
        assert_unpublished(&state);
        let completion = output(queued).await;
        // Exercise the actual child rejection AND the app's post-dispatch
        // reconciliation. Fresh current-authority work need not be empty.
        drop(crate::update::update(&mut state, completion));
        assert_unpublished(&state);
        assert!(!runtime::controller(&state).rows.current(&old));
        assert_no_rich(&server.calls);
        if changed_authority {
            assert!(runtime::has_current_authority(&state));
            let fresh =
                runtime::controller(&state).rows.pending_flight().unwrap();
            assert_ne!(fresh.request, old.request);
            assert_ne!(fresh.visit, old.visit);
            assert!(runtime::controller(&state).rows.current(fresh));
        } else {
            assert!(
                runtime::controller(&state).rows.pending_flight().is_none()
            );
        }
    }
}

/// Reach a loaded viewport, so invalidation checks cannot pass merely because
/// the initial count/member sequence had not finished.
async fn settle_home(state: &mut State) {
    use crate::domains::ui::home_rows::runtime;
    for _ in 0..32 {
        let Some(mut stream) =
            iced_runtime::task::into_stream(runtime::reconcile(state))
        else {
            return;
        };
        let mut completed = false;
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(message) = action {
                drop(apply(state, message));
                completed = true;
                break;
            }
        }
        assert!(completed, "queued Home read must yield a completion");
    }
    panic!("Home must reach a stable bounded viewport");
}
fn home_requests(server: &HttpFixture) -> Vec<serde_json::Value> {
    server
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(path, _)| path.ends_with("home/rows:read"))
        .map(|(_, body)| body.clone())
        .collect()
}

#[tokio::test]
async fn corrected_home_exact_return_recovers_summaries_after_real_browse_eviction()
 {
    use crate::domains::ui::{
        home_rows::runtime, shell_ui::return_point::NavigationReturnPoint,
        tabs::TabState,
    };
    let (mut state, server, libraries) = fixture_with_movies(400).await;
    server.home_supported.store(true, Ordering::SeqCst);
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    state.domains.ui.state.scope = Scope::Home;
    state.tab_manager.set_active_tab(TabId::Home);
    settle_home(&mut state).await;
    let spec = runtime::specs(&state)
        .into_iter()
        .find(|s| runtime::controller(&state).rows.loaded(&s.key).is_some())
        .unwrap();
    let retained = runtime::controller(&state)
        .rows
        .loaded(&spec.key)
        .unwrap()
        .clone();
    let target = retained.members[0].card.clone();
    let visit = runtime::controller(&state).rows.visit();
    let stamp = runtime::controller(&state).rows.stamp().cloned().unwrap();
    if let Some(TabState::Home(tab)) =
        state.tab_manager.get_tab_mut(TabId::Home)
    {
        tab.focus.scroll_y = 37.;
        tab.focus.active_carousel = Some(spec.key.carousel.clone());
    }
    let origin = NavigationReturnPoint::capture(
        &state.domains.ui.state,
        &state.tab_manager,
    );
    state.domains.ui.state.scope = Scope::BrowseAll;
    drop(runtime::reconcile(&mut state));
    let message = output(reconcile(&mut state)).await;
    drop(apply(&mut state, message));
    let geometry = crate::domains::ui::views::library::geometry(
        &state,
        ViewMode::Wide,
        state.window_size.width,
    );
    let mut disclosed = std::collections::HashSet::new();
    for start in (0..360).step_by(40) {
        let surface = library_surface::retained_mut(&mut state)
            .surface_mut(library_surface::SurfaceId::BrowseAll);
        surface.viewport_height = 100_000.;
        surface.scroll_y =
            (start / geometry.columns) as f32 * geometry.row_height;
        let message = output(card_summaries::ensure_browse(&mut state)).await;
        drop(apply(&mut state, message));
        for (_, body) in server
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| path.ends_with("cards:resolve"))
        {
            for id in body["media_ids"].as_array().unwrap() {
                disclosed.insert(id.to_string());
            }
        }
    }
    assert!(
        disclosed.len() > 256,
        "exercise actual response-driven shared-cache eviction"
    );
    origin.restore(&mut state.domains.ui.state, &mut state.tab_manager);
    assert!(
        card_summaries::lookup(
            &state,
            target.media_id,
            Some(target.library_id)
        )
        .is_none()
    );
    assert_eq!(
        runtime::controller(&state)
            .rows
            .loaded(&spec.key)
            .map(|w| (&w.window, w.total, &w.members)),
        Some((&retained.window, retained.total, &retained.members))
    );
    let before = home_requests(&server).len();
    let task = runtime::reconcile(&mut state);
    assert!(
        iced_runtime::task::into_stream(runtime::reconcile(&mut state))
            .is_none(),
        "only one summary recovery flight"
    );
    drop(apply(&mut state, output(task).await));
    settle_home(&mut state).await;
    let requests = home_requests(&server);
    assert!(requests.len() > before);
    for request in &requests[before..] {
        assert_eq!(request["expected"], serde_json::to_value(&stamp).unwrap());
        let windows = request["windows"].as_array().unwrap();
        assert!(windows.len() <= 8);
        assert!(
            windows.iter().all(|w| w["limit"].as_u64().unwrap() > 0),
            "retained counts must not bootstrap again"
        );
        assert!(
            windows
                .iter()
                .map(|w| w["limit"].as_u64().unwrap())
                .sum::<u64>()
                <= 50
        );
    }
    assert!(
        card_summaries::lookup(
            &state,
            target.media_id,
            Some(target.library_id)
        )
        .unwrap()
        .summary
        .is_some()
    );
    assert_eq!(runtime::controller(&state).rows.visit(), visit);
    assert_eq!(
        runtime::controller(&state)
            .rows
            .loaded(&spec.key)
            .map(|w| (&w.window, w.total, &w.members)),
        Some((&retained.window, retained.total, &retained.members))
    );
    let Some(TabState::Home(tab)) = state.tab_manager.get_tab(TabId::Home)
    else {
        panic!()
    };
    assert_eq!(tab.focus.scroll_y, 37.);
    assert_eq!(tab.focus.active_carousel.as_ref(), Some(&spec.key.carousel));
    assert!(
        state
            .domains
            .ui
            .state
            .repo_accessor
            .get(&target.media_id)
            .is_err()
    );
    assert_no_rich(&server.calls);
}

#[tokio::test]
async fn corrected_home_empty_curated_rows_leave_no_geometry_or_focus_gaps() {
    use crate::domains::ui::{
        home_rows::runtime, tabs::TabState,
        views::virtual_carousel::CarouselKey,
    };
    let (mut state, server, libraries) = fixture().await;
    server.home_supported.store(true, Ordering::SeqCst);
    server.empty_curated.store(true, Ordering::SeqCst);
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    state.domains.ui.state.scope = Scope::Home;
    state.tab_manager.set_active_tab(TabId::Home);
    state
        .domains
        .ui
        .state
        .carousel_focus
        .set_keyboard_active(Some(CarouselKey::Custom("ContinueWatching")));
    settle_home(&mut state).await;
    let specs = runtime::specs(&state);
    assert_eq!(specs.len(), 3);
    assert!(
        specs
            .iter()
            .all(|s| !matches!(s.key.carousel, CarouselKey::Custom(_)))
    );
    let Some(TabState::Home(tab)) = state.tab_manager.get_tab(TabId::Home)
    else {
        panic!()
    };
    assert_eq!(
        tab.focus.ordered_keys,
        specs
            .iter()
            .map(|s| s.key.carousel.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(tab.focus.section_geometry.len(), specs.len());
    for (index, spec) in specs.iter().enumerate() {
        assert_eq!(
            tab.focus.section_top_y(&spec.key.carousel),
            Some(
                20. * state.domains.ui.state.scaled_layout.scale
                    + index as f32
                        * (runtime::section_height(&state)
                            + 30. * state.domains.ui.state.scaled_layout.scale)
            )
        );
        assert_eq!(
            tab.focus.section_height(&spec.key.carousel),
            Some(runtime::section_height(&state))
        );
    }
    assert_eq!(
        tab.focus.active_carousel.as_ref(),
        Some(&specs[0].key.carousel)
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .carousel_focus
            .keyboard_active_key
            .as_ref(),
        Some(&specs[0].key.carousel)
    );
    let requests = home_requests(&server);
    let curated = requests
        .iter()
        .flat_map(|r| r["windows"].as_array().unwrap())
        .filter(|w| w["row_key"]["kind"] != "library")
        .count();
    assert_eq!(curated, 5, "each hidden Empty fact is requested once");
    assert_eq!(runtime::controller(&state).rows.hidden_empty_rows(), 5);
    assert!(runtime::controller(&state).rows.retained_rows() <= 8);
    assert_no_rich(&server.calls);
}

#[tokio::test]
async fn corrected_home_unsubmitted_library_draft_and_global_search_do_not_change_query()
 {
    use crate::domains::ui::{home_rows::runtime, tabs::TabState};
    use ferrex_core::player_prelude::UiGenre;
    let (mut state, server, libraries) = fixture().await;
    let id = libraries[0].id;
    let other = libraries[1].id;
    metadata(&mut state, libraries).await;
    // Metadata registers libraries; tabs are created lazily through this owner.
    // Establish both retained queries before capturing the unsubmitted baseline.
    for library in [id, other] {
        assert!(matches!(
            state.tab_manager.get_or_create_tab(TabId::Library(library)),
            TabState::Library(_)
        ));
    }
    let query_for = |state: &State, id| {
        runtime::specs(state).into_iter().find(|s| matches!(s.wire, ferrex_core::api::types::home_rows::HomeRowKey::Library { library_id, .. } if library_id == id)).unwrap()
    };
    let baseline = query_for(&state, id);
    let other_baseline = query_for(&state, other);
    if let Some(TabState::Library(tab)) =
        state.tab_manager.get_tab_mut(TabId::Library(id))
    {
        assert!(tab.query.submitted.is_none());
        tab.query.draft.genres = vec![UiGenre::Action];
    } else {
        panic!()
    }
    state.domains.search.state.query = "unsubmitted global search".into();
    assert_eq!(
        serde_json::to_value(query_for(&state, id).query).unwrap(),
        serde_json::to_value(&baseline.query).unwrap()
    );
    assert_eq!(query_for(&state, id).key, baseline.key);
    state.domains.ui.state.scope = Scope::Library(id);
    state.tab_manager.set_active_tab(TabId::Library(id));
    state.domains.ui.state.selected_genres = vec![UiGenre::Action];
    drop(library_ui::update_library_ui(
        &mut state,
        LibraryUiMessage::ApplyFilters,
    ));
    let applied = query_for(&state, id);
    assert_ne!(applied.key, baseline.key);
    assert_eq!(
        applied.query.as_ref().unwrap().filters.genres,
        vec!["action"]
    );
    assert!(applied.query.as_ref().unwrap().search.is_none());
    assert_eq!(query_for(&state, other).key, other_baseline.key);
    // Search is supported on accepted/imported library filters, but it is never
    // borrowed from the independent global Search editor.
    if let Some(TabState::Library(tab)) =
        state.tab_manager.get_tab_mut(TabId::Library(id))
    {
        tab.query.submitted.as_mut().unwrap().search =
            Some("accepted library search".into());
        tab.query.draft.genres.clear();
    }
    state.domains.search.state.query = "another unsubmitted search".into();
    assert_eq!(
        query_for(&state, id).query.unwrap().search.map(|q| q.text),
        Some("accepted library search".into())
    );
    assert_no_rich(&server.calls);
}

#[tokio::test]
async fn corrected_home_observed_watch_and_catalog_events_reobserve_and_reject_delayed_work()
 {
    use crate::common::messages::{CrossDomainEvent, cross_domain};
    use crate::domains::ui::{
        home_rows::{actions, runtime},
        tabs::TabState,
    };
    use crate::domains::{auth, library};
    use ferrex_core::player_prelude::UserWatchState;
    for event in 0..7 {
        let (mut state, server, libraries) = fixture().await;
        let owner = libraries[1].id;
        server.home_supported.store(true, Ordering::SeqCst);
        metadata(&mut state, libraries).await;
        capabilities(&mut state).await;
        state.domains.ui.state.scope = Scope::Home;
        state.tab_manager.set_active_tab(TabId::Home);
        settle_home(&mut state).await;
        let spec = runtime::specs(&state)
            .into_iter()
            .find(|s| runtime::controller(&state).rows.loaded(&s.key).is_some())
            .unwrap();
        let member = runtime::controller(&state)
            .rows
            .loaded(&spec.key)
            .unwrap()
            .members[0]
            .clone();
        let visit = runtime::controller(&state).rows.visit();
        let generation = runtime::controller(&state).rows.generation();
        if let Some(TabState::Home(tab)) =
            state.tab_manager.get_tab_mut(TabId::Home)
        {
            tab.focus.scroll_y = 37.;
        }
        let poster = member.poster_key(
            visit,
            spec.key.carousel.clone(),
            &spec.key.query,
        );
        let action = actions::update(
            &mut state,
            actions::Message::Start(poster, actions::Action::Details),
        )
        .task;
        assert!(runtime::controller(&state).actions.has_pending_read());
        let delayed_action = output(action).await;
        let loaded_range = runtime::controller(&state)
            .rows
            .loaded(&spec.key)
            .unwrap()
            .window
            .range
            .clone();
        let target_index = loaded_range.end;
        let vc = state
            .domains
            .ui
            .state
            .carousel_registry
            .get_mut(&spec.key.carousel)
            .unwrap();
        assert!(
            target_index <= vc.max_start_index(),
            "event {event}: fixture needs an uncached page after {loaded_range:?}"
        );
        // The controller keeps scroll/index/visible metrics coherent. A raw
        // scroll_x write is discarded when initialize reapplies configuration.
        vc.set_index_position(target_index as f32);
        runtime::initialize(&mut state);
        let demands = runtime::demand(&state, &runtime::specs(&state));
        let moved = demands
            .iter()
            .find(|demand| demand.retained.row == spec.key)
            .unwrap();
        assert!(!moved.visible.is_empty());
        assert!(moved.visible.start >= loaded_range.end);
        let delayed_read = runtime::reconcile(&mut state);
        let pending = runtime::controller(&state)
            .rows
            .pending_flight()
            .unwrap_or_else(|| {
                panic!("event {event}: uncached demand must queue a real read")
            })
            .clone();
        assert!(runtime::controller(&state).rows.current(&pending));
        assert_eq!(pending.visit, visit);
        assert_eq!(pending.generation, generation);
        assert!(pending.windows.iter().any(|window| {
            window.row == spec.key
                && !window.range.is_empty()
                && window.range.start >= loaded_range.end
        }));
        eprintln!(
            "event {event}: loaded={loaded_range:?}, target_index={target_index}, pending={:?}",
            pending.windows
        );
        match event {
            0 | 1 => {
                let mut watched = UserWatchState::new();
                watched.completed.insert(member.card.media_id.to_uuid());
                if event == 1 {
                    state.domains.media.state.user_watch_state = Some(watched);
                    watched = UserWatchState::new();
                }
                server.watch_sequence.store(9 + event, Ordering::SeqCst);
                drop(auth::update::update_auth(
                    &mut state,
                    auth::messages::AuthMessage::WatchStatusLoaded(Ok(watched)),
                ));
                assert_eq!(
                    state
                        .domains
                        .media
                        .state
                        .user_watch_state
                        .as_ref()
                        .unwrap()
                        .completed
                        .contains(member.card.media_id.as_uuid()),
                    event == 0
                );
            }
            2 => {
                server.catalog_sequence.store(9, Ordering::SeqCst);
                let media = Media::Movie(Box::new(movie_reference(
                    owner,
                    MovieBatchId::new(1).unwrap(),
                    99,
                )));
                drop(library::update::update_library(
                    &mut state,
                    library::messages::LibraryMessage::MediaDiscovered(vec![
                        media,
                    ]),
                ));
            }
            3 => {
                server.catalog_sequence.store(10, Ordering::SeqCst);
                let media = Media::Movie(Box::new(movie_reference(
                    owner,
                    MovieBatchId::new(1).unwrap(),
                    99,
                )));
                drop(library::update::update_library(
                    &mut state,
                    library::messages::LibraryMessage::MediaUpdated(media),
                ));
            }
            4 => {
                server.catalog_sequence.store(11, Ordering::SeqCst);
                drop(library::update::update_library(
                    &mut state,
                    library::messages::LibraryMessage::MediaDeleted(
                        member.card.media_id,
                    ),
                ));
            }
            5 => {
                server.catalog_sequence.store(12, Ordering::SeqCst);
                drop(cross_domain::handle_event(
                    &mut state,
                    CrossDomainEvent::LibraryUpdated,
                ));
            }
            6 => {
                server.catalog_sequence.store(13, Ordering::SeqCst);
                drop(cross_domain::handle_event(
                    &mut state,
                    CrossDomainEvent::MediaListChanged,
                ));
            }
            _ => unreachable!(),
        }
        assert_eq!(runtime::controller(&state).rows.visit(), visit);
        assert!(runtime::controller(&state).rows.generation() > generation);
        assert!(runtime::controller(&state).rows.stamp().is_none());
        assert!(
            !runtime::controller(&state).rows.current(&pending),
            "event {event}: invalidation must revoke the captured pending read"
        );
        drop(apply(&mut state, delayed_action));
        let message = output(delayed_read).await;
        drop(apply(&mut state, message));
        assert!(
            runtime::controller(&state).rows.stamp().is_none(),
            "delayed read cannot republish pre-event rows"
        );
        assert!(
            matches!(state.domains.ui.state.view, ViewState::Library),
            "delayed action cannot navigate"
        );
        assert!(
            state
                .domains
                .ui
                .state
                .repo_accessor
                .get(&member.card.media_id)
                .is_err(),
            "delayed action cannot install its reference"
        );
        let before = home_requests(&server).len();
        settle_home(&mut state).await;
        let requests = home_requests(&server);
        assert!(requests.len() > before);
        assert!(requests[before]["expected"].is_null());
        let stamp = runtime::controller(&state).rows.stamp().unwrap();
        assert_eq!(
            stamp.watch_sequence,
            server.watch_sequence.load(Ordering::SeqCst)
        );
        assert_eq!(
            stamp.catalog_sequence,
            server.catalog_sequence.load(Ordering::SeqCst)
        );
        let Some(TabState::Home(tab)) = state.tab_manager.get_tab(TabId::Home)
        else {
            panic!()
        };
        assert_eq!(tab.focus.scroll_y, 37.);
        let rich = server
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| path.contains("references:resolve"))
            .count();
        assert_eq!(
            rich, 1,
            "only the explicit, now-rejected Details action may hydrate"
        );
    }
}

#[tokio::test]
async fn corrected_home_successful_progress_event_reobserves_a_saturated_viewport()
 {
    use crate::domains::media::messages::MediaMessage;
    use crate::domains::ui::{home_rows::runtime, tabs::TabState};
    let (mut state, server, libraries) = fixture().await;
    server.home_supported.store(true, Ordering::SeqCst);
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    state.domains.ui.state.scope = Scope::Home;
    state.tab_manager.set_active_tab(TabId::Home);
    settle_home(&mut state).await;
    let spec = runtime::specs(&state)
        .into_iter()
        .find(|s| runtime::controller(&state).rows.loaded(&s.key).is_some())
        .unwrap();
    let member = runtime::controller(&state)
        .rows
        .loaded(&spec.key)
        .unwrap()
        .members[0]
        .clone();
    let visit = runtime::controller(&state).rows.visit();
    let generation = runtime::controller(&state).rows.generation();
    if let Some(TabState::Home(tab)) =
        state.tab_manager.get_tab_mut(TabId::Home)
    {
        tab.focus.scroll_y = 37.;
    }
    server.watch_sequence.store(9, Ordering::SeqCst);
    let task = crate::update::update(
        &mut state,
        DomainMessage::Media(MediaMessage::ProgressUpdateSent(
            member.card.media_id,
            50.,
            100.,
        )),
    );
    assert!(runtime::controller(&state).rows.generation() > generation);
    assert_eq!(runtime::controller(&state).rows.visit(), visit);
    let mut stream = iced_runtime::task::into_stream(task).unwrap();
    let mut completed = false;
    while let Some(action) = stream.next().await {
        if let iced_runtime::Action::Output(mut message) = action {
            let message = loop {
                match message {
                    DomainMessage::ContentScoped {
                        authority,
                        message: inner,
                    } => {
                        assert!(authority.is_current(&state));
                        message = *inner;
                    }
                    other => break other,
                }
            };
            if matches!(
                message,
                DomainMessage::Ui(UiMessage::Library(
                    LibraryUiMessage::HomeRows(_)
                ))
            ) {
                drop(apply(&mut state, message));
                completed = true;
                break;
            }
        }
    }
    assert!(
        completed,
        "actual root progress dispatch must queue fresh Home observation"
    );
    settle_home(&mut state).await;
    assert_eq!(
        runtime::controller(&state)
            .rows
            .stamp()
            .unwrap()
            .watch_sequence,
        9
    );
    assert!(
        state
            .domains
            .media
            .state
            .user_watch_state
            .as_ref()
            .unwrap()
            .in_progress
            .contains_key(member.card.media_id.as_uuid())
    );
    let Some(TabState::Home(tab)) = state.tab_manager.get_tab(TabId::Home)
    else {
        panic!()
    };
    assert_eq!(tab.focus.scroll_y, 37.);
    assert_no_rich(&server.calls);
}

#[tokio::test]
async fn corrected_home_exact_return_observes_newer_browse_revision() {
    use crate::domains::ui::{
        home_rows::runtime, shell_ui::return_point::NavigationReturnPoint,
        tabs::TabState,
    };
    let (mut state, server, libraries) = fixture().await;
    server.home_supported.store(true, Ordering::SeqCst);
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    state.domains.ui.state.scope = Scope::Home;
    state.tab_manager.set_active_tab(TabId::Home);
    settle_home(&mut state).await;
    let visit = runtime::controller(&state).rows.visit();
    if let Some(TabState::Home(tab)) =
        state.tab_manager.get_tab_mut(TabId::Home)
    {
        tab.focus.scroll_y = 37.;
    }
    let origin = NavigationReturnPoint::capture(
        &state.domains.ui.state,
        &state.tab_manager,
    );
    state.domains.ui.state.scope = Scope::BrowseAll;
    drop(runtime::reconcile(&mut state));
    server.catalog_sequence.store(9, Ordering::SeqCst);
    let message = output(reconcile(&mut state)).await;
    drop(apply(&mut state, message));
    drop(card_summaries::reconcile(&mut state));
    let message = output(card_summaries::ensure_browse(&mut state)).await;
    drop(apply(&mut state, message));
    assert_eq!(
        card_summaries::observed_stamp(&state)
            .unwrap()
            .catalog_sequence,
        9
    );
    origin.restore(&mut state.domains.ui.state, &mut state.tab_manager);
    let generation = runtime::controller(&state).rows.generation();
    let before = home_requests(&server).len();
    settle_home(&mut state).await;
    assert!(runtime::controller(&state).rows.generation() > generation);
    assert_eq!(runtime::controller(&state).rows.visit(), visit);
    assert_eq!(
        runtime::controller(&state)
            .rows
            .stamp()
            .unwrap()
            .catalog_sequence,
        9
    );
    assert!(home_requests(&server)[before]["expected"].is_null());
    let Some(TabState::Home(tab)) = state.tab_manager.get_tab(TabId::Home)
    else {
        panic!()
    };
    assert_eq!(tab.focus.scroll_y, 37.);
    assert_no_rich(&server.calls);
}

#[tokio::test]
async fn corrected_home_verified_missing_summaries_do_not_create_recovery_loops()
 {
    use crate::domains::ui::home_rows::runtime;
    let (mut state, server, libraries) = fixture().await;
    server.home_supported.store(true, Ordering::SeqCst);
    server.missing_home_summaries.store(true, Ordering::SeqCst);
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    state.domains.ui.state.scope = Scope::Home;
    state.tab_manager.set_active_tab(TabId::Home);
    settle_home(&mut state).await;
    let spec = runtime::specs(&state)
        .into_iter()
        .find(|s| runtime::controller(&state).rows.loaded(&s.key).is_some())
        .unwrap();
    let loaded = runtime::controller(&state).rows.loaded(&spec.key).unwrap();
    assert!(!loaded.members.is_empty());
    for member in &loaded.members {
        assert!(
            card_summaries::lookup(
                &state,
                member.card.media_id,
                Some(member.card.library_id)
            )
            .unwrap()
            .summary
            .is_none()
        );
    }
    let before = home_requests(&server).len();
    for _ in 0..16 {
        assert!(
            iced_runtime::task::into_stream(runtime::reconcile(&mut state))
                .is_none()
        );
    }
    assert_eq!(home_requests(&server).len(), before);
    assert_no_rich(&server.calls);
}
#[tokio::test]
async fn corrected_home_two_row_summary_recovery_finishes_visible_tails_overscan_and_negative_hits()
 {
    use crate::domains::ui::{
        home_rows::runtime, shell_ui::return_point::NavigationReturnPoint,
    };
    let (mut state, server, libraries) = fixture_with_movies(400).await;
    server.home_supported.store(true, Ordering::SeqCst);
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    state.domains.ui.state.scope = Scope::Home;
    state.tab_manager.set_active_tab(TabId::Home);
    runtime::initialize(&mut state);
    let first = runtime::specs(&state)[0].key.carousel.clone();
    let vc = state
        .domains
        .ui
        .state
        .carousel_registry
        .get(&first)
        .unwrap();
    state.window_size.width = (vc.item_width + vc.item_spacing) * 30.;
    settle_home(&mut state).await;
    let demands = runtime::demand(&state, &runtime::specs(&state));
    assert_eq!(demands.len(), 2);
    assert!(
        demands
            .iter()
            .all(|d| d.visible == (0..30) && d.retained.range == (0..32))
    );
    let retained = demands
        .iter()
        .map(|d| {
            runtime::controller(&state)
                .rows
                .loaded(&d.retained.row)
                .unwrap()
                .clone()
        })
        .collect::<Vec<_>>();
    let visit = runtime::controller(&state).rows.visit();
    let stamp = runtime::controller(&state).rows.stamp().cloned().unwrap();
    let origin = NavigationReturnPoint::capture(
        &state.domains.ui.state,
        &state.tab_manager,
    );
    state.domains.ui.state.scope = Scope::BrowseAll;
    let home_width = state.window_size.width;
    state.window_size.width = 1280.;
    drop(runtime::reconcile(&mut state));
    let message = output(reconcile(&mut state)).await;
    drop(apply(&mut state, message));
    let geometry = crate::domains::ui::views::library::geometry(
        &state,
        ViewMode::Wide,
        state.window_size.width,
    );
    for start in (0..360).step_by(40) {
        let surface = library_surface::retained_mut(&mut state)
            .surface_mut(library_surface::SurfaceId::BrowseAll);
        surface.viewport_height = 100_000.;
        surface.scroll_y =
            (start / geometry.columns) as f32 * geometry.row_height;
        let message = output(card_summaries::ensure_browse(&mut state)).await;
        drop(apply(&mut state, message));
    }
    origin.restore(&mut state.domains.ui.state, &mut state.tab_manager);
    state.window_size.width = home_width;
    for old in &retained {
        assert!(old.members.iter().all(|member| {
            !card_summaries::has_presentation(
                &state,
                member.card.media_id,
                member.card.library_id,
                &stamp,
            )
        }));
    }
    // Real successful Home replies install verified negative summary results.
    // Those entries must cover their positions on the next bounded flight.
    server.missing_home_summaries.store(true, Ordering::SeqCst);
    let before = home_requests(&server).len();
    settle_home(&mut state).await;
    let requests = home_requests(&server);
    let recovered = &requests[before..];
    assert_eq!(
        recovered.len(),
        2,
        "A30+B20, then B10 and both overscan tails; no repeating prefix"
    );
    let windows = recovered[0]["windows"].as_array().unwrap();
    assert_eq!(windows.len(), 2);
    assert_eq!(
        (windows[0]["start"].as_u64(), windows[0]["limit"].as_u64()),
        (Some(0), Some(30))
    );
    assert_eq!(
        (windows[1]["start"].as_u64(), windows[1]["limit"].as_u64()),
        (Some(0), Some(20))
    );
    let second = recovered[1]["windows"].as_array().unwrap();
    assert!(
        second
            .iter()
            .any(|w| w["row_key"] == windows[1]["row_key"] && w["start"] == 20)
    );
    for request in recovered {
        assert_eq!(request["expected"], serde_json::to_value(&stamp).unwrap());
        let windows = request["windows"].as_array().unwrap();
        assert!(windows.len() <= 8);
        assert!(
            windows
                .iter()
                .map(|w| w["limit"].as_u64().unwrap())
                .sum::<u64>()
                <= 50
        );
    }
    for old in retained {
        let now = runtime::controller(&state)
            .rows
            .loaded(&old.window.row)
            .unwrap();
        assert_eq!(
            (&now.window, now.total, &now.members),
            (&old.window, old.total, &old.members)
        );
        for member in &now.members {
            let card = card_summaries::lookup(
                &state,
                member.card.media_id,
                Some(member.card.library_id),
            )
            .unwrap();
            assert!(card.summary.is_none());
            assert!(
                state
                    .domains
                    .ui
                    .state
                    .repo_accessor
                    .get(&member.card.media_id)
                    .is_err()
            );
        }
    }
    assert_eq!(runtime::controller(&state).rows.visit(), visit);
    for _ in 0..16 {
        assert!(
            iced_runtime::task::into_stream(runtime::reconcile(&mut state))
                .is_none()
        );
    }
    assert_eq!(home_requests(&server).len(), requests.len());
    assert!(runtime::controller(&state).rows.retained_rows() <= 8);
    assert!(runtime::controller(&state).rows.retained_members() <= 256);
    assert_no_rich(&server.calls);
}

#[tokio::test]
async fn corrected_home_five_empty_facts_do_not_starve_four_or_more_than_eight_libraries()
 {
    use crate::domains::ui::{
        home_rows::{demand::CountState, runtime},
        tabs::TabState,
    };
    for movie_libraries in [4, 10] {
        let (mut state, server, libraries) =
            fixture_with_libraries(400, movie_libraries).await;
        let library_count = libraries.len();
        server.home_supported.store(true, Ordering::SeqCst);
        server.empty_curated.store(true, Ordering::SeqCst);
        metadata(&mut state, libraries).await;
        capabilities(&mut state).await;
        state.domains.ui.state.scope = Scope::Home;
        state.tab_manager.set_active_tab(TabId::Home);
        let height = (runtime::section_height(&state)
            + 30. * state.domains.ui.state.scaled_layout.scale)
            * (library_count + 6) as f32;
        state.window_size.height = height;
        if let Some(TabState::Home(tab)) =
            state.tab_manager.get_tab_mut(TabId::Home)
        {
            tab.focus.viewport_height = height;
        }
        settle_home(&mut state).await;
        let specs = runtime::specs(&state);
        let demands = runtime::demand(&state, &specs);
        assert_eq!(runtime::controller(&state).rows.hidden_empty_rows(), 5);
        assert_eq!(specs.len(), library_count);
        assert_eq!(demands.len(), library_count);
        assert_eq!(
            runtime::controller(&state).rows.retained_rows(),
            library_count
        );
        let stamp = runtime::controller(&state).rows.stamp().unwrap();
        for demand in &demands {
            assert!(matches!(
                runtime::controller(&state).rows.count(&demand.retained.row),
                CountState::Populated(_)
            ));
            let loaded = runtime::controller(&state)
                .rows
                .loaded(&demand.retained.row)
                .unwrap();
            assert_eq!(loaded.window, demand.retained);
            assert!(loaded.members.iter().all(|member| {
                card_summaries::has_presentation(
                    &state,
                    member.card.media_id,
                    member.card.library_id,
                    stamp,
                )
            }));
        }
        let before = home_requests(&server).len();
        for _ in 0..16 {
            settle_home(&mut state).await;
        }
        assert_eq!(home_requests(&server).len(), before);
        for request in home_requests(&server) {
            let windows = request["windows"].as_array().unwrap();
            assert!(windows.len() <= 8);
            assert!(
                windows
                    .iter()
                    .map(|w| w["limit"].as_u64().unwrap())
                    .sum::<u64>()
                    <= 50
            );
        }
        assert_no_rich(&server.calls);
    }
}

#[tokio::test]
async fn corrected_home_active_summaries_over_256_converge_without_rereading_finished_rows()
 {
    use crate::domains::ui::{home_rows::runtime, tabs::TabState};
    let (mut state, server, libraries) = fixture_with_movies(600).await;
    server.home_supported.store(true, Ordering::SeqCst);
    server.empty_curated.store(true, Ordering::SeqCst);
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    state.domains.ui.state.scope = Scope::Home;
    state.tab_manager.set_active_tab(TabId::Home);
    state.window_size.height = 10_000.;
    if let Some(TabState::Home(tab)) =
        state.tab_manager.get_tab_mut(TabId::Home)
    {
        tab.focus.viewport_height = 10_000.;
    }
    runtime::initialize(&mut state);
    let carousel = runtime::specs(&state)[0].key.carousel.clone();
    let vc = state
        .domains
        .ui
        .state
        .carousel_registry
        .get(&carousel)
        .unwrap();
    state.window_size.width = (vc.item_width + vc.item_spacing) * 320.;
    settle_home(&mut state).await;
    let demands = runtime::demand(&state, &runtime::specs(&state));
    let stamp = runtime::controller(&state).rows.stamp().unwrap();
    let mut ids = std::collections::HashSet::new();
    for demand in &demands {
        let loaded = runtime::controller(&state)
            .rows
            .loaded(&demand.retained.row)
            .unwrap();
        assert_eq!(loaded.window, demand.retained);
        for member in &loaded.members {
            ids.insert(member.card.media_id);
            assert!(card_summaries::has_presentation(
                &state,
                member.card.media_id,
                member.card.library_id,
                stamp
            ));
        }
    }
    assert_eq!(ids.len(), 640);
    assert_eq!(runtime::controller(&state).rows.retained_members(), 640);
    let before = home_requests(&server).len();
    for _ in 0..16 {
        settle_home(&mut state).await;
    }
    assert_eq!(home_requests(&server).len(), before);
    assert_no_rich(&server.calls);
}

#[tokio::test]
async fn corrected_home_active_byte_refusal_is_atomic_stable_and_recovers_on_contraction()
 {
    use crate::domains::ui::{
        home_rows::{demand::Failure, runtime},
        tabs::TabState,
    };
    let (mut state, server, libraries) = fixture_with_movies(600).await;
    server.home_supported.store(true, Ordering::SeqCst);
    server.empty_curated.store(true, Ordering::SeqCst);
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    state.domains.ui.state.scope = Scope::Home;
    state.tab_manager.set_active_tab(TabId::Home);
    state.window_size.height = 10_000.;
    if let Some(TabState::Home(tab)) =
        state.tab_manager.get_tab_mut(TabId::Home)
    {
        tab.focus.viewport_height = 10_000.;
    }
    settle_home(&mut state).await;
    let original = runtime::demand(&state, &runtime::specs(&state))
        .iter()
        .flat_map(|d| {
            runtime::controller(&state)
                .rows
                .loaded(&d.retained.row)
                .unwrap()
                .members
                .iter()
        })
        .map(|m| {
            (
                m.card.clone(),
                card_summaries::lookup(
                    &state,
                    m.card.media_id,
                    Some(m.card.library_id),
                )
                .unwrap(),
            )
        })
        .collect::<Vec<_>>();
    let visit = runtime::controller(&state).rows.visit();
    let stamp = runtime::controller(&state).rows.stamp().cloned().unwrap();
    let carousel = runtime::specs(&state)[0].key.carousel.clone();
    let vc = state
        .domains
        .ui
        .state
        .carousel_registry
        .get(&carousel)
        .unwrap();
    state.window_size.width = (vc.item_width + vc.item_spacing) * 320.;
    // Fifty such summaries plus JSON overhead remain below the 256 KiB wire
    // ceiling; enough successive active entries exceed the retained 2 MiB cap.
    server.home_theme_bytes.store(4_500, Ordering::SeqCst);
    loop {
        let demands = runtime::demand(&state, &runtime::specs(&state));
        if demands.iter().any(|d| {
            runtime::controller(&state).rows.failure(&d.retained.row)
                == Some(&Failure::PresentationCapacity)
        }) {
            break;
        }
        let prior = demands
            .iter()
            .filter_map(|d| {
                runtime::controller(&state)
                    .rows
                    .loaded(&d.retained.row)
                    .cloned()
            })
            .collect::<Vec<_>>();
        let completion = output(runtime::reconcile(&mut state)).await;
        drop(apply(&mut state, completion));
        if demands.iter().any(|d| {
            runtime::controller(&state).rows.failure(&d.retained.row)
                == Some(&Failure::PresentationCapacity)
        }) {
            for old in prior {
                let loaded = runtime::controller(&state)
                    .rows
                    .loaded(&old.window.row)
                    .unwrap();
                assert_eq!(
                    (&loaded.window, loaded.total, &loaded.members),
                    (&old.window, old.total, &old.members)
                );
            }
            break;
        }
        assert!(
            home_requests(&server).len() < 32,
            "fixture must reach a retained-byte refusal"
        );
    }
    assert_eq!(runtime::controller(&state).rows.visit(), visit);
    assert_eq!(runtime::controller(&state).rows.stamp(), Some(&stamp));
    for (key, card) in original {
        assert_eq!(
            card_summaries::lookup(&state, key.media_id, Some(key.library_id)),
            Some(card)
        );
    }
    let before = home_requests(&server).len();
    for _ in 0..16 {
        settle_home(&mut state).await;
    }
    assert_eq!(
        home_requests(&server).len(),
        before,
        "stationary refusal must not retry automatically"
    );
    state.window_size.width = 1280.;
    settle_home(&mut state).await;
    let demands = runtime::demand(&state, &runtime::specs(&state));
    assert!(demands.iter().all(|d| {
        runtime::controller(&state)
            .rows
            .failure(&d.retained.row)
            .is_none()
    }));
    let before = home_requests(&server).len();
    for _ in 0..16 {
        settle_home(&mut state).await;
    }
    assert_eq!(home_requests(&server).len(), before);
    assert_no_rich(&server.calls);
}

/// These are controlled widget-layout reports, not a native fit measurement.
#[tokio::test]
async fn natural_home_geometry_keeps_far_focus_and_demand_and_rejects_old_visits()
 {
    use crate::domains::ui::home_rows::{
        geometry::{self, MeasuredRow, Report},
        runtime,
    };
    let (mut state, server, libraries) = fixture_with_libraries(80, 1000).await;
    server.home_supported.store(true, Ordering::SeqCst);
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    state.domains.ui.state.scope = Scope::Home;
    state.tab_manager.set_active_tab(TabId::Home);
    drop(runtime::reconcile(&mut state));
    let specs = runtime::specs(&state);
    let width = state.window_size.width;
    let old = geometry::sections(&state, &specs, width);
    let far = old.last().unwrap().descriptor.key.carousel.clone();
    if let Some(TabState::Home(tab)) =
        state.tab_manager.get_tab_mut(TabId::Home)
    {
        tab.focus.active_carousel = Some(far.clone());
        tab.focus.scroll_y = old.last().unwrap().top + 5.;
        tab.focus.viewport_height = 400.;
    }
    let report = Report {
        visit: runtime::controller(&state).rows.visit(),
        generation: runtime::controller(&state).rows.generation(),
        width,
        content_width: width - 8.,
        scale: state.domains.ui.state.scaled_layout.scale,
        title_size: state.domains.ui.state.size_provider.font.title,
        subtitle_size: state.domains.ui.state.size_provider.font.subtitle,
        row_height: state.domains.ui.state.scaled_layout.row_height,
        font: iced::Font::with_name("Inter"),
        font_version: geometry::font_version(),
        text_size: iced::Pixels(16.),
        rows: geometry::constructed_sections(&old, &runtime::vertical(&state))
            .into_iter()
            .map(|index| MeasuredRow {
                descriptor: old[index].descriptor.clone(),
                height: 63.,
            })
            .collect(),
    };
    drop(crate::update::update(
        &mut state,
        runtime::message(runtime::Message::Measured(report.clone())),
    ));
    let measured = geometry::sections(&state, &specs, width);
    assert!(measured.iter().all(|section| section.measured));
    assert_eq!(measured.last().unwrap().height, 63.);
    let Some(TabState::Home(tab)) = state.tab_manager.get_tab(TabId::Home)
    else {
        panic!()
    };
    assert_eq!(
        tab.focus.section_top_y(&far),
        Some(measured.last().unwrap().top)
    );
    assert_eq!(measured.last().unwrap().top - tab.focus.scroll_y, -5.);
    let demanded = runtime::demand(&state, &specs);
    assert!(demanded.iter().any(|d| d.retained.row.carousel == far));
    for demand in demanded {
        assert!(
            measured
                .iter()
                .find(|section| section.descriptor.key == demand.retained.row)
                .unwrap()
                .intersects(&runtime::vertical(&state))
        );
    }
    let before = measured.clone();
    let mut stale = report.clone();
    stale.generation = stale.generation.wrapping_add(1);
    for row in &mut stale.rows {
        row.height = 999.;
    }
    drop(crate::update::update(
        &mut state,
        runtime::message(runtime::Message::Measured(stale)),
    ));
    assert_eq!(geometry::sections(&state, &specs, width), before);
    runtime::start_visit(&mut state);
    drop(runtime::reconcile(&mut state));
    assert_ne!(runtime::controller(&state).rows.visit(), report.visit);
    drop(crate::update::update(
        &mut state,
        runtime::message(runtime::Message::Measured(report)),
    ));
    assert!(
        geometry::sections(&state, &runtime::specs(&state), width)
            .iter()
            .all(|section| !section.measured)
    );
    assert_no_rich(&server.calls);
}

/// Controlled native extents expose duplicate-title active rail differences;
/// these heights are fixture inputs, not a measured native capture.
#[tokio::test]
async fn natural_home_geometry_duplicate_titles_keep_active_extents_and_anchor()
{
    use crate::domains::ui::{
        home_rows::{
            geometry::{self, Kind, MeasuredRow, Report},
            runtime,
        },
        views::virtual_carousel::focus::FocusSource,
    };
    fn report(state: &State) -> Report {
        let specs = runtime::specs(state);
        Report {
            visit: runtime::controller(state).rows.visit(),
            generation: runtime::controller(state).rows.generation(),
            width: state.window_size.width,
            content_width: state.window_size.width - 8.,
            scale: state.domains.ui.state.scaled_layout.scale,
            title_size: state.domains.ui.state.size_provider.font.title,
            subtitle_size: state.domains.ui.state.size_provider.font.subtitle,
            row_height: state.domains.ui.state.scaled_layout.row_height,
            font: iced::Font::with_name("Inter"),
            font_version: geometry::font_version(),
            text_size: iced::Pixels(16.),
            rows: specs
                .iter()
                .map(|spec| {
                    let descriptor = geometry::descriptor(state, spec);
                    let height = match descriptor.kind {
                        Kind::Carousel { active: true } => 650.,
                        Kind::Carousel { active: false } => 645.,
                        Kind::Status { .. } => {
                            panic!("fixture must have ready carousels")
                        }
                    };
                    MeasuredRow { descriptor, height }
                })
                .collect(),
        }
    }
    let (mut state, server, libraries) = fixture().await;
    server.home_supported.store(true, Ordering::SeqCst);
    server.empty_curated.store(true, Ordering::SeqCst);
    state.window_size.height = 10_000.;
    state.domains.ui.state.scaled_layout =
        crate::infra::constants::calculations::ScaledLayout::new(1.5, 20.);
    state.domains.ui.state.size_provider =
        crate::infra::design_tokens::SizeProvider::new(
            crate::infra::design_tokens::ScalingContext::new()
                .with_user_scale(1.5),
        );
    // Metadata installation initializes retained Home geometry. Establish the
    // intended scale before that initial layout, not as a later scale change.
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    state.domains.ui.state.scope = Scope::Home;
    state.tab_manager.set_active_tab(TabId::Home);
    let Some(TabState::Home(tab)) = state.tab_manager.get_tab_mut(TabId::Home)
    else {
        panic!("fixture must retain the Home tab")
    };
    // Home demand uses the retained viewport when it is positive. Set both
    // owners before normal reads; window height alone is not that contract.
    tab.focus.viewport_height = state.window_size.height;
    tab.focus.scroll_y = 0.;
    settle_home(&mut state).await;
    let specs = runtime::specs(&state);
    let movies = specs
        .iter()
        .filter(|spec| spec.title == "Movies")
        .collect::<Vec<_>>();
    assert_eq!(movies.len(), 2);
    let viewport = runtime::vertical(&state);
    let demands = runtime::demand(&state, &specs);
    let row_states = specs
        .iter()
        .map(|spec| {
            let rows = &runtime::controller(&state).rows;
            format!(
                "{:?}: count={:?}, failure={:?}, loaded={:?}, kind={:?}",
                spec.key.carousel,
                rows.count(&spec.key),
                rows.failure(&spec.key),
                rows.loaded(&spec.key).map(|loaded| (
                    loaded.window.range.clone(),
                    loaded.members.len()
                )),
                geometry::descriptor(&state, spec).kind
            )
        })
        .collect::<Vec<_>>();
    eprintln!(
        "controlled geometry fixture: window_height={}, Home viewport={viewport:?}, demand={demands:?}, rows={row_states:?}",
        state.window_size.height
    );
    assert_eq!(viewport, 0.0..10_000.0);
    assert_eq!(
        runtime::controller(&state).rows.hidden_empty_rows(),
        5,
        "curated rows must be omitted only after real Empty admission: {row_states:?}"
    );
    assert_eq!(specs.len(), 3, "only the fixture libraries remain");
    for spec in &movies {
        let rows = &runtime::controller(&state).rows;
        assert_eq!(
            rows.count(&spec.key).total(),
            Some(40),
            "both Movies counts must come through admission: {row_states:?}"
        );
        assert!(rows.failure(&spec.key).is_none(), "{row_states:?}");
        let loaded = rows.loaded(&spec.key).unwrap_or_else(|| {
            panic!("both Movies rows need admitted members: {row_states:?}")
        });
        assert!(!loaded.members.is_empty(), "{row_states:?}");
        assert!(
            loaded.members.iter().all(|member| spec.key.accepts(member)),
            "typed members must belong to their Movies row"
        );
        assert!(
            demands.iter().any(|d| d.retained.row == spec.key
                && !d.visible.is_empty()
                && d.visible
                    .clone()
                    .all(|index| runtime::member(&state, &spec.key, index)
                        .is_some())),
            "both ready Movies rows must cover actual demand: {row_states:?}"
        );
        assert!(
            matches!(
                geometry::descriptor(&state, spec).kind,
                Kind::Carousel { .. }
            ),
            "geometry must see both normally admitted carousels: {row_states:?}"
        );
    }
    assert!(runtime::controller(&state).rows.stamp().is_some());
    assert_no_rich(&server.calls);
    let first = movies[0].key.clone();
    let second = movies[1].key.clone();
    state.domains.ui.state.carousel_focus.clear_all();
    state
        .domains
        .ui
        .state
        .carousel_focus
        .set_keyboard_active(Some(second.carousel.clone()));
    runtime::initialize(&mut state);
    let old_report = report(&state);
    assert!(geometry::valid(&state, &old_report));
    drop(crate::update::update(
        &mut state,
        runtime::message(runtime::Message::Measured(old_report.clone())),
    ));
    let old = geometry::sections(&state, &specs, state.window_size.width);
    let a = old.iter().find(|row| row.descriptor.key == first).unwrap();
    let b = old.iter().find(|row| row.descriptor.key == second).unwrap();
    assert_eq!(a.height, 645.);
    assert_eq!(b.height, 650.);
    assert_eq!(a.descriptor.kind, Kind::Carousel { active: false });
    assert_eq!(b.descriptor.kind, Kind::Carousel { active: true });
    let old_top = b.top;
    let members = runtime::controller(&state)
        .rows
        .loaded(&second)
        .unwrap()
        .members
        .clone();
    if let Some(TabState::Home(tab)) =
        state.tab_manager.get_tab_mut(TabId::Home)
    {
        tab.focus.active_carousel = Some(second.carousel.clone());
        tab.focus.scroll_y = old_top + 10.;
        tab.focus.viewport_height = 700.;
    }
    state
        .domains
        .ui
        .state
        .carousel_focus
        .set_keyboard_active(Some(first.carousel.clone()));
    assert!(
        !geometry::valid(&state, &old_report),
        "obsolete active layout report must be rejected"
    );
    runtime::initialize(&mut state);
    let now = geometry::sections(&state, &specs, state.window_size.width);
    let a = now.iter().find(|row| row.descriptor.key == first).unwrap();
    let b = now.iter().find(|row| row.descriptor.key == second).unwrap();
    assert_eq!(a.height, 650.);
    assert_eq!(b.height, 645.);
    assert_eq!(
        b.top - old_top,
        5.,
        "first row's active rail changes the following offset"
    );
    let Some(TabState::Home(tab)) = state.tab_manager.get_tab(TabId::Home)
    else {
        panic!()
    };
    assert_eq!(
        b.top - tab.focus.scroll_y,
        -10.,
        "same ready body remains anchored as active variants change"
    );
    assert_eq!(tab.focus.section_top_y(&second.carousel), Some(b.top));
    assert_eq!(tab.focus.section_height(&second.carousel), Some(645.));
    assert_eq!(
        runtime::controller(&state)
            .rows
            .loaded(&second)
            .unwrap()
            .members,
        members
    );
    // Preserve the renderer's union: mouse-hover and keyboard rows can both
    // have rails, rather than changing composition to force one active row.
    state
        .domains
        .ui
        .state
        .carousel_focus
        .set_hovered(Some(second.carousel.clone()));
    state.domains.ui.state.carousel_focus.last_source = FocusSource::Mouse;
    assert!(geometry::carousel_active(
        &state,
        &first.carousel,
        std::time::Instant::now()
    ));
    assert!(geometry::carousel_active(
        &state,
        &second.carousel,
        std::time::Instant::now()
    ));
    assert_eq!(
        geometry::descriptor(&state, movies[1]).kind,
        Kind::Carousel { active: true }
    );
    assert_no_rich(&server.calls);
}

#[derive(Debug, Clone, Copy)]
struct NativeHomeViewport {
    bounds: iced::Rectangle,
    content: iced::Rectangle,
    translation: iced::Vector,
}
struct NativeHomeUi {
    renderer: iced::Renderer,
    cache: iced_runtime::user_interface::Cache,
    target: iced::widget::Id,
}
impl NativeHomeUi {
    async fn new(target: iced::widget::Id) -> Self {
        use iced::advanced::renderer::Headless;
        Self {
            renderer: <iced::Renderer as Headless>::new(
                iced::Font::DEFAULT,
                iced::Pixels(16.0),
                Some("wgpu"),
            )
            .await
            .expect("headless renderer for the actual Home widget tree"),
            cache: iced_runtime::user_interface::Cache::new(),
            target,
        }
    }
    fn operate(
        &mut self,
        state: &State,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        let mut ui = iced_runtime::UserInterface::build(
            crate::domains::ui::home_rows::view::content(state),
            state.window_size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        ui.operate(&self.renderer, operation);
        self.cache = ui.into_cache();
    }
    fn redraw(
        &mut self,
        state: &State,
    ) -> (Vec<UiMessage>, Option<NativeHomeViewport>) {
        self.redraw_with_bounds(state, None)
    }
    fn redraw_with_bounds(
        &mut self,
        state: &State,
        relayout: Option<iced::Size>,
    ) -> (Vec<UiMessage>, Option<NativeHomeViewport>) {
        use iced::advanced::widget::{Operation, operation::Scrollable};
        struct Observe<'a> {
            id: &'a iced::widget::Id,
            viewport: Option<NativeHomeViewport>,
        }
        impl Operation for Observe<'_> {
            fn traverse(
                &mut self,
                operate: &mut dyn FnMut(&mut dyn Operation),
            ) {
                operate(self);
            }
            fn scrollable(
                &mut self,
                id: Option<&iced::widget::Id>,
                bounds: iced::Rectangle,
                content: iced::Rectangle,
                translation: iced::Vector,
                _state: &mut dyn Scrollable,
            ) {
                if id == Some(self.id) {
                    assert!(self.viewport.is_none(), "unique native target");
                    self.viewport = Some(NativeHomeViewport {
                        bounds,
                        content,
                        translation,
                    });
                }
            }
        }
        let mut ui = iced_runtime::UserInterface::build(
            crate::domains::ui::home_rows::view::content(state),
            state.window_size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        // Match pinned Winit's resize path: relayout the existing root before
        // rebuilding program.view. Its callbacks still belong to the old view.
        if let Some(bounds) = relayout {
            ui = ui.relayout(bounds, &mut self.renderer);
        }
        let mut messages = Vec::new();
        ui.update(
            &[iced::Event::Window(iced::window::Event::RedrawRequested(
                std::time::Instant::now(),
            ))],
            iced::mouse::Cursor::Unavailable,
            &mut self.renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        let mut observed = Observe {
            id: &self.target,
            viewport: None,
        };
        ui.operate(&self.renderer, &mut observed);
        let viewport = observed.viewport;
        self.cache = ui.into_cache();
        (messages, viewport)
    }
    async fn apply(&mut self, state: &mut State, messages: Vec<UiMessage>) {
        let tasks = messages
            .into_iter()
            .map(|message| {
                crate::update::update(state, DomainMessage::Ui(message))
            })
            .collect::<Vec<_>>();
        self.drain(state, tasks).await;
    }
    async fn drain(
        &mut self,
        state: &mut State,
        mut tasks: Vec<iced::Task<DomainMessage>>,
    ) {
        let mut completed = 0;
        while let Some(task) = tasks.pop() {
            let Some(mut actions) = iced_runtime::task::into_stream(task)
            else {
                continue;
            };
            while let Some(action) = actions.next().await {
                completed += 1;
                assert!(completed < 150, "bounded native Home task drainage");
                match action {
                    iced_runtime::Action::Output(message) => {
                        tasks.push(crate::update::update(state, message));
                    }
                    iced_runtime::Action::Widget(mut operation) => {
                        self.operate(state, operation.as_mut());
                    }
                    other => panic!("unexpected native Home effect {other:?}"),
                }
            }
        }
    }
}

#[tokio::test]
async fn native_home_viewport_survives_reconcile_counts_resize_scale_and_reaches_end()
 {
    use crate::domains::ui::{
        home_rows::{geometry, runtime},
        shell_ui::return_point::NavigationReturnPoint,
        update_handlers::virtual_carousel_helpers::restore_all_tab_carousel_scroll_positions,
        views::virtual_carousel::{CarouselKey, VirtualCarouselMessage},
        window_ui::WindowUiMessage,
    };
    use iced::advanced::widget::operation::scrollable::{
        AbsoluteOffset, scroll_to,
    };
    fn native_event_count(messages: &[UiMessage], key: &CarouselKey) -> usize {
        messages.iter().filter(|message| matches!(message,
            UiMessage::VirtualCarousel(VirtualCarouselMessage::ViewportChanged(owner, _))
                if owner == key
        )).count()
    }
    fn assert_end(
        state: &State,
        key: &runtime::RowSpec,
        observed: NativeHomeViewport,
    ) {
        let vc = state
            .domains
            .ui
            .state
            .carousel_registry
            .get(&key.key.carousel)
            .unwrap();
        let native_max =
            (observed.content.width - observed.bounds.width).max(0.0);
        assert!((vc.max_scroll - native_max).abs() < 0.1);
        assert!((observed.translation.x - native_max).abs() < 0.1);
        assert!(
            (observed.content.x + observed.content.width
                - observed.translation.x
                - observed.bounds.x
                - observed.bounds.width)
                .abs()
                < 0.1,
            "last native card edge must be inside the actual viewport"
        );
        assert!((vc.scroll_x - native_max).abs() < 0.1);
        let stride = vc.item_width + vc.item_spacing;
        let total = runtime::controller(state)
            .rows
            .count(&key.key)
            .total()
            .unwrap();
        let expected = (observed.translation.x / stride).floor() as usize
            ..(((observed.translation.x + observed.bounds.width) / stride)
                .ceil() as usize)
                .min(total);
        let demands = runtime::demand(state, &runtime::specs(state));
        let demand =
            demands.iter().find(|d| d.retained.row == key.key).unwrap();
        assert_eq!(demand.visible, expected);
        assert!(demand.visible.contains(&(total - 1)));
    }
    let (mut state, server, libraries) = fixture_with_libraries(800, 20).await;
    state.window_size = iced::Size::new(900.0, 700.0);
    server.home_supported.store(true, Ordering::SeqCst);
    server.empty_curated.store(true, Ordering::SeqCst);
    metadata(&mut state, libraries).await;
    capabilities(&mut state).await;
    state.domains.ui.state.scope = Scope::Home;
    state.tab_manager.set_active_tab(TabId::Home);
    if let Some(TabState::Home(tab)) =
        state.tab_manager.get_tab_mut(TabId::Home)
    {
        tab.focus.viewport_height = state.window_size.height;
        tab.focus.scroll_y = 0.0;
    }
    settle_home(&mut state).await;
    let spec = runtime::specs(&state).into_iter().next().unwrap();
    let vc = state
        .domains
        .ui
        .state
        .carousel_registry
        .get(&spec.key.carousel)
        .unwrap();
    let id = vc.scrollable_id.clone();
    assert_eq!(
        vc.viewport_width, 900.0,
        "new carousel bootstrap is unmeasured"
    );
    let mut ui = NativeHomeUi::new(id.clone()).await;
    let (messages, native) = ui.redraw(&state);
    let native = native.expect("initial native target");
    assert!(native.bounds.width < state.window_size.width);
    assert!(native_event_count(&messages, &spec.key.carousel) > 0);
    ui.apply(&mut state, messages).await;
    assert_eq!(
        state
            .domains
            .ui
            .state
            .carousel_registry
            .get(&spec.key.carousel)
            .unwrap()
            .viewport_width,
        native.bounds.width,
        "full Root reconciliation must preserve the actual callback width"
    );

    // Preserve the retained native tree. Count refresh and equal bounds must
    // not require another callback after Iced has deduplicated the viewport.
    runtime::invalidate(&mut state);
    settle_home(&mut state).await;
    assert_eq!(
        state
            .domains
            .ui
            .state
            .carousel_registry
            .get(&spec.key.carousel)
            .unwrap()
            .viewport_width,
        native.bounds.width
    );
    let (messages, unchanged) = ui.redraw(&state);
    assert_eq!(unchanged.unwrap().bounds, native.bounds);
    assert_eq!(native_event_count(&messages, &spec.key.carousel), 0);
    ui.apply(&mut state, messages).await;
    let end = state
        .domains
        .ui
        .state
        .carousel_registry
        .get(&spec.key.carousel)
        .unwrap()
        .max_scroll;
    ui.operate(
        &state,
        &mut scroll_to::<()>(
            id.clone(),
            AbsoluteOffset {
                x: Some(end),
                y: None,
            },
        ),
    );
    let (messages, end_viewport) = ui.redraw(&state);
    assert!(native_event_count(&messages, &spec.key.carousel) > 0);
    ui.apply(&mut state, messages).await;
    assert_end(&state, &spec, end_viewport.unwrap());

    // Drive the native vertical widget far enough that this row is not even an
    // offscreen template representative. Its registry width/end must survive.
    let vertical_id = match state.tab_manager.get_tab(TabId::Home).unwrap() {
        TabState::Home(tab) => tab.focus.scrollable_id.clone(),
        _ => unreachable!(),
    };
    ui.operate(
        &state,
        &mut scroll_to::<()>(
            vertical_id.clone(),
            AbsoluteOffset {
                x: None,
                y: Some(f32::MAX),
            },
        ),
    );
    let (messages, _) = ui.redraw(&state);
    ui.apply(&mut state, messages).await;
    let sections = geometry::sections(
        &state,
        &runtime::specs(&state),
        geometry::width(&state),
    );
    assert!(
        !geometry::constructed_sections(&sections, &runtime::vertical(&state))
            .contains(&0),
        "target must leave the actual constructed set"
    );
    let (messages, offscreen) = ui.redraw(&state);
    assert!(offscreen.is_none(), "target native row is not constructed");
    ui.apply(&mut state, messages).await;
    let retained = state
        .domains
        .ui
        .state
        .carousel_registry
        .get(&spec.key.carousel)
        .unwrap();
    assert_eq!(retained.viewport_width, native.bounds.width);
    assert!((retained.scroll_x - end).abs() < 0.1);
    ui.operate(
        &state,
        &mut scroll_to::<()>(
            vertical_id,
            AbsoluteOffset {
                x: None,
                y: Some(0.0),
            },
        ),
    );
    let (messages, _) = ui.redraw(&state);
    ui.apply(&mut state, messages).await;
    let restore = restore_all_tab_carousel_scroll_positions(&mut state)
        .map(DomainMessage::Ui);
    ui.drain(&mut state, vec![restore]).await;
    let (messages, returned) = ui.redraw(&state);
    ui.apply(&mut state, messages).await;
    assert_end(&state, &spec, returned.expect("returned native row"));

    // Exact navigation return retains the same carousel owner and width.
    let origin = NavigationReturnPoint::capture(
        &state.domains.ui.state,
        &state.tab_manager,
    );
    let visit = runtime::controller(&state).rows.visit();
    state.domains.ui.state.scope = Scope::BrowseAll;
    drop(runtime::reconcile(&mut state));
    origin.restore(&mut state.domains.ui.state, &mut state.tab_manager);
    settle_home(&mut state).await;
    assert_eq!(runtime::controller(&state).rows.visit(), visit);
    assert_eq!(
        state
            .domains
            .ui
            .state
            .carousel_registry
            .get(&spec.key.carousel)
            .unwrap()
            .viewport_width,
        native.bounds.width
    );
    let (messages, returned) = ui.redraw(&state);
    ui.apply(&mut state, messages).await;
    assert_end(&state, &spec, returned.unwrap());

    // Relayout the retained old root before applying the window message, as
    // pinned Winit permits. No new callback owner or forced notification is
    // needed: the unchanged native callback remains accepted through Root.
    for width in [1_000.0, 950.0] {
        let resized_size = iced::Size::new(width, state.window_size.height);
        let (messages, resized) =
            ui.redraw_with_bounds(&state, Some(resized_size));
        let resized = resized.expect("relayout keeps target constructed");
        assert!(native_event_count(&messages, &spec.key.carousel) > 0);
        ui.apply(
            &mut state,
            vec![UiMessage::Window(WindowUiMessage::WindowResized(
                resized_size,
            ))],
        )
        .await;
        ui.apply(&mut state, messages).await;
        assert_eq!(
            state
                .domains
                .ui
                .state
                .carousel_registry
                .get(&spec.key.carousel)
                .unwrap()
                .viewport_width,
            resized.bounds.width
        );
        let (messages, same_bounds) = ui.redraw(&state);
        assert_eq!(same_bounds.unwrap().bounds, resized.bounds);
        assert_eq!(
            native_event_count(&messages, &spec.key.carousel),
            0,
            "accepted changed-bounds notification must survive native deduplication"
        );
        ui.apply(&mut state, messages).await;
        assert_eq!(
            state
                .domains
                .ui
                .state
                .carousel_registry
                .get(&spec.key.carousel)
                .unwrap()
                .viewport_width,
            resized.bounds.width
        );
    }
    state.domains.ui.state.scaled_layout =
        crate::infra::constants::calculations::ScaledLayout::new(1.5, 15.0);
    state.domains.ui.state.size_provider =
        crate::infra::design_tokens::SizeProvider::new(
            crate::infra::design_tokens::ScalingContext::new()
                .with_user_scale(1.5),
        );
    runtime::initialize(&mut state);
    let (messages, scaled) = ui.redraw(&state);
    let scaled = scaled.unwrap();
    ui.apply(&mut state, messages).await;
    assert_eq!(
        state
            .domains
            .ui
            .state
            .carousel_registry
            .get(&spec.key.carousel)
            .unwrap()
            .viewport_width,
        scaled.bounds.width
    );
    let end = state
        .domains
        .ui
        .state
        .carousel_registry
        .get(&spec.key.carousel)
        .unwrap()
        .max_scroll;
    ui.operate(
        &state,
        &mut scroll_to::<()>(
            id,
            AbsoluteOffset {
                x: Some(end),
                y: None,
            },
        ),
    );
    let (messages, scaled_end) = ui.redraw(&state);
    ui.apply(&mut state, messages).await;
    assert_end(&state, &spec, scaled_end.unwrap());
    assert_no_rich(&server.calls);
}
