//! Real local HTTP request accounting for cold native reducers; no live service.
use super::*;
use crate::domains::ui::{
    library_ui::{self, browse_actions, scoped_indices},
    messages::UiMessage,
    shell_ui::Scope,
    tabs::TabId,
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
        MediaOps, MovieBatchId, SeasonID, SeasonReference, Series,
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
        atomic::{AtomicBool, Ordering},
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
struct HttpFixture {
    url: String,
    calls: Calls,
    stop: Arc<AtomicBool>,
    preparing: Arc<AtomicBool>,
    rich: Arc<AtomicBool>,
    supported: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Drop for HttpFixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.thread.take().unwrap().join().unwrap();
    }
}
impl HttpFixture {
    fn new(grant: ContentAccessSnapshot, movies: Vec<Media>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let calls = Calls::default();
        let ledger = calls.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        let preparing = Arc::new(AtomicBool::new(false));
        let prepare_once = preparing.clone();
        let rich = Arc::new(AtomicBool::new(false));
        let rich_enabled = rich.clone();
        let supported = Arc::new(AtomicBool::new(true));
        let supports_cards = supported.clone();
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
                let stamp = AllLibraryIndexStamp {
                    account_id: grant.account_id,
                    server_id: grant.server_id,
                    policy_revision: grant.policy_revision,
                    corpus_revision: grant.corpus_revision,
                    catalog_sequence: 7,
                    watch_sequence: 8,
                };
                let response = match path.as_str() {
                    "/api/v1/users/me/content-access" => {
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
                            supported_sorts: vec![SortBy::Title],
                            supported_filter_modes: vec![],
                            max_members: 100_000,
                        })
                        .unwrap(),
                    ),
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
                        let items = req.media_ids.into_iter().map(|id| { let media = movies.iter().find(|m| m.media_id() == id).unwrap(); ResolvedMediaCard { media_id: id, library_id: Some(owner(media)), summary: Some(MediaCardSummary { title: format!("Distinct summary {id}"), year: Some(2026), synopsis: Some(format!("Unique synopsis for {id}: 東京 and Unicode retain native shaping.")), poster_iid: Some(Uuid::from_u128(80)), backdrop_iid: Some(Uuid::from_u128(81)) }) } }).collect();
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
            thread: Some(thread),
            preparing,
            rich,
            supported,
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
    let DomainMessage::Ui(UiMessage::Library(message)) = message else {
        panic!("wrong domain completion")
    };
    library_ui::update_library_ui(state, message)
}
async fn fixture() -> (State, HttpFixture, Vec<Library>) {
    let stub = TestApiService::new("fixture");
    let user = stub.fetch_current_user().await.unwrap();
    let libraries = vec![
        Library::new("One".into(), LibraryType::Movies, vec![]),
        Library::new("Two".into(), LibraryType::Movies, vec![]),
        Library::new("Shows".into(), LibraryType::Series, vec![]),
    ];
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
    let mut movies: Vec<Media> = (1..=80)
        .map(|i| {
            Media::Movie(Box::new(movie_reference(
                libraries[i as usize % 2].id,
                MovieBatchId::new(1).unwrap(),
                i,
            )))
        })
        .collect();
    movies.extend(
        (1..=40).map(|i| Media::Series(Box::new(series(libraries[2].id, i)))),
    );
    let server = HttpFixture::new(grant.clone(), movies);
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
    surfaces.preferences_requested = true;
    surfaces.preferences.browse = ViewMode::Wide;
    (state, server, libraries)
}
async fn metadata(state: &mut State, libraries: Vec<Library>) {
    drop(catalogue_bootstrap::update(
        state,
        catalogue_bootstrap::Message::Requested(libraries),
    ));
    let message = output(catalogue_bootstrap::reconcile(state)).await;
    drop(apply(state, message));
    assert!(!catalogue_bootstrap::rich_ready(state));
}
async fn capabilities(state: &mut State) {
    library_surface::retained_mut(state).preferences_ready = true;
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
    library_surface::retained_mut(&mut state).preferences_ready = true;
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
    assert!(library_surface::retained(&state).bootstrap.error.is_some());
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
        "home",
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
            "home" => state.domains.ui.state.scope = Scope::Home,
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
            library_surface::retained(&state).bootstrap.error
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
