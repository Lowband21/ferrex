//! Protected TCP acceptance checks for native Home counts and bounded windows.
use anyhow::Result;
use axum::{Router, http::StatusCode};
use axum_test::{TestResponse, TestServer};
use ferrex_core::traits::media_ops::MediaOps;
use ferrex_core::{
    api::{
        routes::v1,
        types::{
            ScalarRange, collection_authoring::CollectionBrowseQuery,
            content_access::UpdateContentAccessRequest,
            discovery::DiscoveryPlaybackHint, home_rows::*,
        },
    },
    database::repositories::indices::home_rows,
    domain::watch::{WatchResumePolicy, WatchStatusFilter},
    query::{
        sorting::simple::compare_media,
        types::{
            MediaFilters, MediaTypeFilter, SearchField, SearchQuery, SortBy,
            SortCriteria, SortOrder,
        },
    },
};
use ferrex_model::{EpisodeID, LibraryId, MediaID, MovieID, SeriesID};
use ferrex_server::infra::{app_state::AppState, startup::NoopStartupHooks};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    cmp::Ordering,
    net::SocketAddr,
    time::{Duration, Instant},
};
use uuid::Uuid;
mod common;
#[path = "fixtures/home_rows.rs"]
mod fixture;
use fixture::{Libraries, episode, episode_file, id, movie_file};

async fn app(
    pool: &PgPool,
    name: &str,
) -> Result<(TestServer, AppState, tempfile::TempDir, Uuid, String)> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, temp) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, name).await?;
    Ok((server, state, temp, owner, format!("Bearer {token}")))
}
async fn permit(
    state: &AppState,
    owner: Uuid,
    libraries: Libraries,
) -> Result<()> {
    state
        .unit_of_work()
        .content_access
        .update_policy(
            owner,
            owner,
            UpdateContentAccessRequest {
                expected_revision: 1,
                all_libraries: false,
                library_ids: vec![
                    LibraryId(libraries.movies),
                    LibraryId(libraries.series),
                    LibraryId(libraries.empty),
                ],
            },
        )
        .await?;
    Ok(())
}
fn movie(n: u128) -> MediaID {
    MediaID::Movie(MovieID(id(n)))
}
fn series(n: u128) -> MediaID {
    MediaID::Series(SeriesID(id(n)))
}
fn query(sort: SortBy, order: SortOrder) -> CollectionBrowseQuery {
    CollectionBrowseQuery {
        filters: MediaFilters::default(),
        search: None,
        expression: None,
        sort: SortCriteria {
            primary: sort,
            order,
            secondary: None,
        },
    }
}
fn window(key: HomeRowKey, start: u32, limit: u16) -> HomeRowWindowRequest {
    HomeRowWindowRequest {
        row_key: key,
        query: None,
        start,
        limit,
    }
}
fn library(
    library: Uuid,
    kind: HomeLibraryMediaKind,
    limit: u16,
) -> HomeRowWindowRequest {
    window(
        HomeRowKey::Library {
            library_id: LibraryId(library),
            media_kind: kind,
        },
        0,
        limit,
    )
}
fn request(windows: Vec<HomeRowWindowRequest>) -> ReadHomeRowsRequest {
    ReadHomeRowsRequest {
        schema_version: 1,
        request_id: Uuid::now_v7(),
        expected: None,
        windows,
    }
}
async fn send(
    server: &TestServer,
    auth: &str,
    body: &ReadHomeRowsRequest,
) -> TestResponse {
    server
        .post(v1::home::READ_ROWS)
        .add_header("authorization", auth)
        .json(body)
        .await
}
async fn read(
    server: &TestServer,
    auth: &str,
    body: &ReadHomeRowsRequest,
) -> ReadHomeRowsResponse {
    let response = send(server, auth, body).await;
    response.assert_status_ok();
    let bytes = response.as_bytes();
    assert!(bytes.len() <= HOME_ROWS_MAX_RESPONSE_BYTES);
    let value: Value = response.json();
    let result: ReadHomeRowsResponse =
        serde_json::from_value(value["data"].clone()).unwrap();
    assert_eq!(result.request_id, body.request_id);
    assert_eq!(result.windows.len(), body.windows.len());
    for (wanted, row) in body.windows.iter().zip(&result.windows) {
        assert_eq!(wanted.row_key, row.row_key);
        assert_eq!(wanted.start, row.start);
        assert_eq!(row.order_revision, HOME_ROWS_ORDER_REVISION);
        assert!(!row.query_hash.is_empty());
        assert!(row.members.len() <= usize::from(wanted.limit));
        match row.state {
            HomeRowWindowState::Ready => {
                assert!(row.total.unwrap() > 0);
                assert!(row.error.is_none());
            }
            HomeRowWindowState::Empty => {
                assert_eq!(row.total, Some(0));
                assert!(row.members.is_empty());
                assert!(row.error.is_none());
            }
            state => {
                assert_eq!(row.total, None);
                assert!(row.members.is_empty());
                let error = row.error.as_ref().unwrap();
                assert_eq!(
                    error.code,
                    match state {
                        HomeRowWindowState::Preparing => HOME_ROW_PREPARING,
                        HomeRowWindowState::Unsupported => HOME_ROW_UNSUPPORTED,
                        _ => HOME_ROW_FAILED,
                    }
                );
                assert_eq!(
                    error.retry_after_seconds,
                    (state == HomeRowWindowState::Preparing).then_some(1)
                );
            }
        }
    }
    result
}
fn error(response: TestResponse, status: StatusCode, message: &str) {
    response.assert_status(status);
    let value: Value = response.json();
    assert_eq!(value["error"]["message"], message);
    assert_eq!(value["error"]["status"], status.as_u16());
    assert!(value["data"].is_null());
}
fn ids(row: &HomeRowWindowResponse) -> Vec<MediaID> {
    row.members.iter().map(|m| m.media_id).collect()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn parental_rating_order_and_membership_match_home_and_browse(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::api::types::catalog_indices::AllLibraryIndicesResponse;
    let (server, state, _temp, owner, auth) =
        app(&pool, "parental_browse").await?;
    let libs = Libraries::new();
    fixture::seed(&pool, libs, 5, 5, false).await?;
    permit(&state, owner, libs).await?;
    // Keep the fixture's padded PG at 2 and blank rating at 4.
    sqlx::query("UPDATE media_metadata_snapshots SET payload=jsonb_set(payload,'{content_rating}',to_jsonb(CASE WHEN media_id=$1 THEN 'NC-17' ELSE '12A' END)) WHERE media_id IN ($1,$2)")
        .bind(id(1)).bind(id(3)).execute(&pool).await?;
    fixture::refresh(&pool).await?;
    for (lib, kind, media) in [
        (
            libs.movies,
            HomeLibraryMediaKind::Movie,
            movie as fn(u128) -> MediaID,
        ),
        (libs.series, HomeLibraryMediaKind::Series, series),
    ] {
        for (order, expected) in [
            (SortOrder::Ascending, [2, 1, 3, 4]),
            (SortOrder::Descending, [1, 2, 3, 4]),
        ] {
            let mut q = query(SortBy::ContentRating, order);
            q.filters.content_ratings =
                [" pg ", "PG", "NC-17", "OTHER", "UNRATED"]
                    .map(String::from)
                    .to_vec();
            let mut w = library(lib, kind, 5);
            let body = json!({
                "schema_version": 1, "library_id": lib, "request_id": Uuid::now_v7(),
                "filters": {"sort": "content_rating", "order": order,
                            "content_ratings": q.filters.content_ratings}
            });
            w.query = Some(q);
            let home = read(&server, &auth, &request(vec![w])).await;
            let expected = expected.map(media);
            assert_eq!(home.windows[0].total, Some(4));
            assert_eq!(ids(&home.windows[0]), expected);

            let response = server
                .post(v1::libraries::ALL_INDICES)
                .add_header("authorization", &auth)
                .json(&body)
                .await;
            response.assert_status_ok();
            let data: Value = response.json();
            let index: AllLibraryIndicesResponse =
                serde_json::from_value(data["data"].clone())?;
            assert_eq!(
                index
                    .items
                    .iter()
                    .map(|item| item.media_id)
                    .collect::<Vec<_>>(),
                expected
            );
            assert_eq!(
                index.counts.movies.total + index.counts.series.total,
                5
            );
        }
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn library_video_order_matches_browse_and_keeps_unknowns_last(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::api::types::catalog_indices::AllLibraryIndicesResponse;
    let (server, state, _temp, owner, auth) = app(&pool, "home_video").await?;
    let libs = Libraries::new();
    fixture::seed(&pool, libs, 3, 3, false).await?;
    permit(&state, owner, libs).await?;
    sqlx::query("UPDATE media_files SET technical_metadata=jsonb_build_object('file_size',file_size), fingerprint_mtime_ms=5000")
        .execute(&pool).await?;
    // The first title has no inspection. Series 2 has its highest bitrate
    // and resolution on different episodes.
    for (file, height, rate) in [
        (movie_file(2), 1080, 14_000_000),
        (movie_file(3), 2160, 8_000_000),
        (episode_file(2, 1), 1080, 4_000_000),
        (episode_file(2, 2), 720, 14_000_000),
        (episode_file(3, 1), 2160, 8_000_000),
    ] {
        let facts = json!({"bit_rate":rate,"video":[{"index":0,"width":height*16/9,"height":height}]});
        sqlx::query("INSERT INTO media_inspections(media_file_id,source_size,source_modified_ms,facts_version,complete,facts)
                     SELECT id,file_size,fingerprint_mtime_ms,$2,false,$3 FROM media_files WHERE id=$1")
            .bind(file).bind(ferrex_transcode::inspect::FACTS_VERSION).bind(facts).execute(&pool).await?;
    }
    fixture::refresh(&pool).await?;
    for (lib, kind, media) in [
        (
            libs.movies,
            HomeLibraryMediaKind::Movie,
            movie as fn(u128) -> MediaID,
        ),
        (libs.series, HomeLibraryMediaKind::Series, series),
    ] {
        for (sort, order, expected) in [
            (SortBy::Bitrate, SortOrder::Ascending, [3, 2, 1]),
            (SortBy::Bitrate, SortOrder::Descending, [2, 3, 1]),
            (SortBy::Resolution, SortOrder::Ascending, [2, 3, 1]),
            (SortBy::Resolution, SortOrder::Descending, [3, 2, 1]),
        ] {
            let expected = expected.map(media);
            let mut row = library(lib, kind, 3);
            row.query = Some(query(sort, order));
            let home = read(&server, &auth, &request(vec![row])).await;
            assert_eq!(
                ids(&home.windows[0]),
                expected,
                "{kind:?} {sort:?} {order:?}"
            );

            let response = server
                .post(v1::libraries::ALL_INDICES)
                .add_header("authorization", &auth)
                .json(&json!({
                    "schema_version": 1, "library_id": lib, "request_id": Uuid::now_v7(),
                    "filters": {"sort": sort, "order": order}
                }))
                .await;
            response.assert_status_ok();
            let data: Value = response.json();
            let index: AllLibraryIndicesResponse =
                serde_json::from_value(data["data"].clone())?;
            assert_eq!(
                index
                    .items
                    .iter()
                    .map(|item| item.media_id)
                    .collect::<Vec<_>>(),
                expected
            );
        }
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_rows_enforce_scope_counts_readiness_and_request_contract_after_048(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _temp, owner, auth) =
        app(&pool, "home_rows_contract").await?;
    let libs = Libraries::new();
    fixture::seed(&pool, libs, 12, 6, false).await?;
    permit(&state, owner, libs).await?;
    let body = request(vec![
        window(HomeRowKey::RecentlyAddedMovies, 0, 4),
        library(libs.movies, HomeLibraryMediaKind::Movie, 4),
    ]);
    server
        .post(v1::home::READ_ROWS)
        .json(&body)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let cold = read(&server, &auth, &body).await;
    assert!(
        cold.windows
            .iter()
            .all(|r| r.state == HomeRowWindowState::Preparing)
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM catalog_index_entries"
        )
        .fetch_one(&pool)
        .await?,
        0,
        "HTTP must not build a cold projection"
    );
    fixture::refresh(&pool).await?;
    let before = read(&server, &auth, &body).await;
    assert_eq!(before.windows[0].total, Some(12));
    assert_eq!(before.windows[1].total, Some(12));
    assert!(!serde_json::to_string(&before)?.contains("PRIVATE HOME TITLE"));
    sqlx::query("UPDATE series SET title='Dirty other library' WHERE id=$1")
        .bind(id(1))
        .execute(&pool)
        .await?;
    let mixed = request(vec![
        window(HomeRowKey::RecentlyAddedMovies, 0, 4),
        library(libs.movies, HomeLibraryMediaKind::Movie, 4),
        library(libs.empty, HomeLibraryMediaKind::Movie, 0),
        HomeRowWindowRequest {
            start: 999,
            ..library(libs.movies, HomeLibraryMediaKind::Movie, 0)
        },
    ]);
    // Duplicate normalized keys are rejected even for disjoint/counts-only ranges.
    error(
        send(&server, &auth, &mixed).await,
        StatusCode::BAD_REQUEST,
        "home_rows_duplicate_window",
    );
    let mixed = request(vec![
        window(HomeRowKey::RecentlyAddedMovies, 0, 4),
        library(libs.movies, HomeLibraryMediaKind::Movie, 0),
        library(libs.empty, HomeLibraryMediaKind::Movie, 0),
        HomeRowWindowRequest {
            start: 999,
            query: Some(query(SortBy::DateAdded, SortOrder::Ascending)),
            ..library(libs.movies, HomeLibraryMediaKind::Movie, 4)
        },
    ]);
    let result = read(&server, &auth, &mixed).await;
    assert_eq!(result.windows[0].state, HomeRowWindowState::Preparing);
    assert_eq!(result.windows[1].state, HomeRowWindowState::Ready);
    assert_eq!(result.windows[1].total, Some(12));
    assert!(result.windows[1].members.is_empty());
    assert_eq!(result.windows[2].state, HomeRowWindowState::Empty);
    assert_eq!(result.windows[3].state, HomeRowWindowState::Ready);
    assert_eq!(result.windows[3].total, Some(12));
    assert!(result.windows[3].members.is_empty());
    let mut changed = body.clone();
    changed.expected = Some(before.stamp);
    error(
        send(&server, &auth, &changed).await,
        StatusCode::CONFLICT,
        HOME_ROWS_CHANGED,
    );
    let mut invalid = body.clone();
    invalid.schema_version = 2;
    error(
        send(&server, &auth, &invalid).await,
        StatusCode::CONFLICT,
        HOME_ROWS_UPGRADE_REQUIRED,
    );
    invalid = body.clone();
    invalid.request_id = Uuid::nil();
    error(
        send(&server, &auth, &invalid).await,
        StatusCode::BAD_REQUEST,
        "home_rows_invalid_request",
    );
    invalid = request(vec![window(HomeRowKey::ContinueWatching, 0, 51)]);
    error(
        send(&server, &auth, &invalid).await,
        StatusCode::BAD_REQUEST,
        "home_rows_invalid_request",
    );
    invalid = request(vec![window(HomeRowKey::ContinueWatching, 0, 0); 9]);
    error(
        send(&server, &auth, &invalid).await,
        StatusCode::BAD_REQUEST,
        "home_rows_invalid_request",
    );
    invalid =
        request(vec![library(libs.hidden, HomeLibraryMediaKind::Movie, 1)]);
    error(
        send(&server, &auth, &invalid).await,
        StatusCode::NOT_FOUND,
        "home_row_scope_unavailable",
    );
    let mut foreign = library(libs.movies, HomeLibraryMediaKind::Movie, 1);
    let mut q = query(SortBy::Title, SortOrder::Ascending);
    q.filters.library_ids = vec![libs.hidden];
    foreign.query = Some(q);
    error(
        send(&server, &auth, &request(vec![foreign])).await,
        StatusCode::BAD_REQUEST,
        "home_rows_invalid_scope",
    );
    let mut contradiction =
        library(libs.movies, HomeLibraryMediaKind::Movie, 1);
    let mut q = query(SortBy::Title, SortOrder::Ascending);
    q.filters.media_type = Some(MediaTypeFilter::Series);
    contradiction.query = Some(q);
    error(
        send(&server, &auth, &request(vec![contradiction])).await,
        StatusCode::BAD_REQUEST,
        "home_rows_invalid_scope",
    );
    let mut duplicate = library(libs.movies, HomeLibraryMediaKind::Movie, 0);
    let mut q = query(SortBy::Title, SortOrder::Ascending);
    q.filters.library_ids = vec![libs.movies, libs.movies];
    q.search = Some(SearchQuery {
        text: "  ".into(),
        fields: vec![SearchField::Title],
        fuzzy: false,
    });
    duplicate.query = Some(q);
    error(
        send(
            &server,
            &auth,
            &request(vec![
                library(libs.movies, HomeLibraryMediaKind::Movie, 1),
                duplicate,
            ]),
        )
        .await,
        StatusCode::BAD_REQUEST,
        "home_rows_duplicate_window",
    );
    let capabilities: Value = server
        .get(v1::libraries::INDEX_CAPABILITIES)
        .add_header("authorization", &auth)
        .await
        .json();
    assert_eq!(capabilities["data"]["home_row_windows_v1"], true);
    state
        .unit_of_work()
        .content_access
        .update_policy(
            owner,
            owner,
            UpdateContentAccessRequest {
                expected_revision: 2,
                all_libraries: false,
                library_ids: vec![],
            },
        )
        .await?;
    let empty = read(
        &server,
        &auth,
        &request(vec![
            window(HomeRowKey::ContinueWatching, 0, 5),
            window(HomeRowKey::RecentlyAddedMovies, 0, 5),
        ]),
    )
    .await;
    assert!(
        empty
            .windows
            .iter()
            .all(|r| r.state == HomeRowWindowState::Empty)
    );
    println!(
        "HOME_ROWS_CONTRACT_EVIDENCE {}",
        json!({"cold_is_preparing_without_inline_extraction":true,"mixed_ready_preparing":true,"empty_counts_only_exhausted_distinct":true,"denied_owners_and_query_scope":true,"normalized_duplicates_and_8_50_bounds":true,"expected_stamp":true,"capability_advertised":true})
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_library_order_matches_native_comparator_and_retains_filters_canonical_metadata(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _temp, owner, auth) =
        app(&pool, "home_rows_order").await?;
    let libs = Libraries::new();
    fixture::seed(&pool, libs, 12, 6, false).await?;
    permit(&state, owner, libs).await?;
    fixture::refresh(&pool).await?;
    let sorts = [
        SortBy::Title,
        SortBy::DateAdded,
        SortBy::CreatedAt,
        SortBy::ReleaseDate,
        SortBy::Rating,
        SortBy::Popularity,
        SortBy::Runtime,
        SortBy::Bitrate,
        SortBy::FileSize,
        SortBy::ContentRating,
        SortBy::Resolution,
        SortBy::LastWatched,
        SortBy::WatchProgress,
    ];
    for (lib, kind, count) in [
        (libs.movies, HomeLibraryMediaKind::Movie, 12),
        (libs.series, HomeLibraryMediaKind::Series, 6),
    ] {
        // The small native oracle uses canonical rich loading outside the Home
        // executor. The scale check never hydrates its full membership.
        let mut native = Vec::new();
        for n in 1..=count {
            let media = state
                .unit_of_work()
                .media_refs
                .get_media_reference(&if kind == HomeLibraryMediaKind::Movie {
                    movie(n)
                } else {
                    series(n)
                })
                .await?;
            if let ferrex_core::types::media::Media::Movie(movie) = &media {
                let technical = movie.file.media_file_metadata.as_ref().expect(
                    "canonical fixture metadata must decode before using the native oracle",
                );
                assert_eq!(technical.file_size, movie.file.size);
                assert_eq!(
                    technical.bitrate,
                    (n % 4 != 0).then_some(1000 + n as u64),
                    "native oracle must retain the intended known/unknown bitrate inputs",
                );
                assert_eq!(
                    technical.height,
                    if n % 4 == 0 {
                        None
                    } else if n % 2 == 0 {
                        Some(2160)
                    } else {
                        Some(1080)
                    },
                    "native oracle must retain the intended known/unknown resolution inputs",
                );
            }
            native.push(media);
        }
        for sort in sorts {
            for order in [SortOrder::Ascending, SortOrder::Descending] {
                let mut expected = native.clone();
                expected.sort_by(|a, b| {
                    compare_media(a, b, sort, order)
                        .filter(|o| *o != Ordering::Equal)
                        .or_else(|| {
                            compare_media(
                                a,
                                b,
                                SortBy::Title,
                                SortOrder::Ascending,
                            )
                            .filter(|o| *o != Ordering::Equal)
                        })
                        .unwrap_or_else(|| {
                            a.media_id().as_uuid().cmp(b.media_id().as_uuid())
                        })
                });
                let mut w = library(lib, kind, 20);
                w.query = Some(query(sort, order));
                let result = read(&server, &auth, &request(vec![w])).await;
                assert_eq!(
                    ids(&result.windows[0]),
                    expected.iter().map(|m| m.media_id()).collect::<Vec<_>>(),
                    "native parity {kind:?} {sort:?} {order:?}"
                );
            }
        }
    }
    let mut filtered = library(libs.movies, HomeLibraryMediaKind::Movie, 20);
    let mut q = query(SortBy::Title, SortOrder::Ascending);
    q.filters.genres = vec![" Action ".into(), "action".into()];
    q.filters.content_ratings = vec![" r ".into(), "R".into()];
    q.filters.year_range = Some(ScalarRange::new(2024, 2024));
    q.filters.rating_range = Some(ScalarRange::new(70, 90));
    q.filters.resolution_range = Some(ScalarRange::new(1000, 1200));
    q.search = Some(SearchQuery {
        text: " 100%_literal ".into(),
        fields: vec![SearchField::Overview, SearchField::Overview],
        fuzzy: false,
    });
    filtered.query = Some(q);
    let retained = read(&server, &auth, &request(vec![filtered])).await;
    assert_eq!(ids(&retained.windows[0]), vec![movie(3)]);
    assert_eq!(retained.windows[0].total, Some(1));
    let retained_query = retained.windows[0].normalized_query.as_ref().unwrap();
    assert_eq!(retained_query.filters.genres, vec!["action"]);
    assert_eq!(retained_query.filters.content_ratings, vec!["R"]);
    assert_eq!(
        retained_query.search.as_ref().unwrap().fields,
        vec![SearchField::Overview]
    );
    // These raw progress and completion rows represent a library before
    // global watch setup. The global projection has its own test below.
    sqlx::query("UPDATE catalog_index_watch_sequence SET global_watch_ready=false WHERE account_id=$1")
        .bind(owner).execute(&pool).await?;
    fixture::movie_progress(
        &pool,
        owner,
        id(3),
        100.0,
        1000.0,
        chrono::Utc::now().timestamp(),
        0,
    )
    .await?;
    let old = chrono::Utc::now().timestamp() - 2 * 86400;
    fixture::movie_progress(&pool, owner, id(4), 100.0, 1000.0, old, 0).await?;
    sqlx::query("INSERT INTO user_completed_media(user_id,media_uuid,media_type,completed_at) VALUES($1,$2,0,$3)").bind(owner).bind(id(2)).bind(old*1000).execute(&pool).await?;
    for (status, wanted) in [
        (WatchStatusFilter::InProgress, vec![movie(3), movie(4)]),
        (WatchStatusFilter::Completed, vec![movie(2)]),
        (
            WatchStatusFilter::Unwatched,
            (1..=12)
                .filter(|n| ![2, 3, 4].contains(n))
                .map(movie)
                .collect(),
        ),
        (
            WatchStatusFilter::RecentlyWatched { days: 1 },
            vec![movie(3)],
        ),
    ] {
        let mut w = library(libs.movies, HomeLibraryMediaKind::Movie, 20);
        let mut q = query(SortBy::Title, SortOrder::Ascending);
        q.filters.watch_status = Some(status);
        w.query = Some(q);
        assert_eq!(
            ids(&read(&server, &auth, &request(vec![w])).await.windows[0]),
            wanted
        );
    }
    let recent = read(
        &server,
        &auth,
        &request(vec![window(HomeRowKey::RecentlyAddedMovies, 0, 12)]),
    )
    .await;
    assert!(
        ids(&recent.windows[0]).contains(&movie(2)),
        "completed titles remain in Recent"
    );
    let mut secondary = library(libs.movies, HomeLibraryMediaKind::Movie, 20);
    let mut q = query(SortBy::Rating, SortOrder::Descending);
    q.sort.secondary = Some(SortBy::Runtime);
    secondary.query = Some(q.clone());
    let unsupported = read(&server, &auth, &request(vec![secondary])).await;
    assert_eq!(
        unsupported.windows[0].state,
        HomeRowWindowState::Unsupported
    );
    assert_eq!(
        serde_json::to_value(
            unsupported.windows[0]
                .normalized_query
                .as_ref()
                .unwrap()
                .sort
                .clone()
        )?,
        serde_json::to_value(q.sort)?
    );
    use ferrex_core::query::expression::{
        QueryExpression, QueryField, QueryPredicate,
    };
    let mut expression = library(libs.movies, HomeLibraryMediaKind::Movie, 2);
    let mut q = query(SortBy::Title, SortOrder::Ascending);
    q.expression = Some(QueryExpression::Predicate {
        predicate: QueryPredicate::Contains {
            field: QueryField::Title,
            text: "Alpha".into(),
        },
    });
    expression.query = Some(q);
    let mut fuzzy = library(libs.movies, HomeLibraryMediaKind::Movie, 2);
    let mut q = query(SortBy::Title, SortOrder::Ascending);
    q.search = Some(SearchQuery {
        text: "Alpha".into(),
        fields: vec![SearchField::Title],
        fuzzy: true,
    });
    fuzzy.query = Some(q);
    let shapes = read(&server, &auth, &request(vec![expression, fuzzy])).await;
    assert!(
        shapes
            .windows
            .iter()
            .all(|r| r.state == HomeRowWindowState::Unsupported)
    );
    assert!(
        shapes.windows[0]
            .normalized_query
            .as_ref()
            .unwrap()
            .expression
            .is_some()
    );
    assert!(
        shapes.windows[1]
            .normalized_query
            .as_ref()
            .unwrap()
            .search
            .as_ref()
            .unwrap()
            .fuzzy
    );
    for (number, title) in
        [(1, "éclair"), (2, "éCLAIR"), (3, "ωmega"), (4, "東京")]
    {
        sqlx::query("UPDATE movie_references SET title=$1 WHERE id=$2")
            .bind(title)
            .bind(id(number))
            .execute(&pool)
            .await?;
    }
    fixture::refresh(&pool).await?;
    let mut w = library(libs.movies, HomeLibraryMediaKind::Movie, 20);
    let mut q = query(SortBy::Title, SortOrder::Ascending);
    q.search = Some(SearchQuery {
        text: "Movie".into(),
        fields: vec![SearchField::Title],
        fuzzy: false,
    });
    w.query = Some(q);
    let unicode = read(
        &server,
        &auth,
        &request(vec![w, window(HomeRowKey::RecentlyAddedMovies, 0, 12)]),
    )
    .await;
    assert_eq!(unicode.windows[0].state, HomeRowWindowState::Unsupported);
    assert_eq!(unicode.windows[1].total, Some(12));
    // Unicode is newly supported in the existing C comparison profile. Check
    // both directions, normalized title ties and bounded offset windows; the
    // earlier native oracle covers every formerly supported ASCII sort.
    for order in [SortOrder::Ascending, SortOrder::Descending] {
        let wanted = match order {
            SortOrder::Ascending => {
                (5..=12).chain([1, 2, 3, 4]).map(movie).collect::<Vec<_>>()
            }
            SortOrder::Descending => [4, 3, 1, 2]
                .into_iter()
                .chain((5..=12).rev())
                .map(movie)
                .collect::<Vec<_>>(),
        };
        let mut full = library(libs.movies, HomeLibraryMediaKind::Movie, 20);
        full.query = Some(query(SortBy::Title, order));
        let mut bounded = full.clone();
        bounded.start = 1;
        bounded.limit = 3;
        let rows = read(&server, &auth, &request(vec![full])).await;
        assert_eq!(rows.windows[0].state, HomeRowWindowState::Ready);
        assert_eq!(rows.windows[0].total, Some(12));
        assert_eq!(ids(&rows.windows[0]), wanted);
        let rows = read(&server, &auth, &request(vec![bounded])).await;
        assert_eq!(ids(&rows.windows[0]), wanted[1..4]);
    }
    // PostgreSQL-only permissive dates cannot silently change a Library sort.
    sqlx::query("UPDATE movie_references SET title='Alpha' WHERE id=$1")
        .bind(id(1))
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||jsonb_build_object('release_date','2024-1-1') WHERE media_kind='movie' AND media_id=$1").bind(id(1)).execute(&pool).await?;
    fixture::refresh(&pool).await?;
    let mut w = library(libs.movies, HomeLibraryMediaKind::Movie, 20);
    w.query = Some(query(SortBy::ReleaseDate, SortOrder::Descending));
    let dates = read(
        &server,
        &auth,
        &request(vec![w, window(HomeRowKey::RecentlyReleasedMovies, 0, 12)]),
    )
    .await;
    assert_eq!(dates.windows[0].state, HomeRowWindowState::Unsupported);
    assert_eq!(dates.windows[1].state, HomeRowWindowState::Ready);
    assert_eq!(dates.windows[1].members.last().unwrap().media_id, movie(12));
    println!(
        "HOME_ROWS_ORDER_EVIDENCE {}",
        json!({"native_comparisons":52,"fields":13,"directions":2,"kinds":2,"optional_reverse_and_title_uuid_fallback":true,"series_unknown_fields":true,"literal_search_and_tenths_rating_filters":true,"watch_filters":true,"unicode_catalog_order_and_windows":true,"secondary_permissive_dates_explicit_unsupported":true})
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_library_title_search_keeps_unicode_case_parity_boundary(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _temp, owner, auth) =
        app(&pool, "home_rows_unicode_search").await?;
    let libs = Libraries::new();
    fixture::seed(&pool, libs, 2, 0, false).await?;
    permit(&state, owner, libs).await?;
    sqlx::query("UPDATE movie_references SET title='Kelvin' WHERE id=$1")
        .bind(id(1))
        .execute(&pool)
        .await?;
    fixture::refresh(&pool).await?;
    let sorted = library(libs.movies, HomeLibraryMediaKind::Movie, 2);
    let ready = read(&server, &auth, &request(vec![sorted.clone()])).await;
    assert_eq!(ready.windows[0].state, HomeRowWindowState::Ready);
    assert_eq!(ready.windows[0].total, Some(2));
    assert!(ids(&ready.windows[0]).contains(&movie(1)));
    let mut searched = sorted;
    let mut q = query(SortBy::Title, SortOrder::Ascending);
    q.search = Some(SearchQuery {
        text: "k".into(),
        fields: vec![SearchField::Title],
        fuzzy: false,
    });
    searched.query = Some(q);
    let rows = read(&server, &auth, &request(vec![searched])).await;
    assert_eq!(rows.windows[0].state, HomeRowWindowState::Unsupported);
    assert_eq!(
        rows.windows[0].error.as_ref().unwrap().code,
        HOME_ROW_UNSUPPORTED
    );
    assert_eq!(
        rows.windows[0]
            .normalized_query
            .as_ref()
            .unwrap()
            .search
            .as_ref()
            .unwrap()
            .text,
        "k"
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn resume_surfaces_keep_direct_positions_and_next_up_across_channel_updates(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::database::{
        repositories::watch_status::PostgresWatchStatusRepository,
        repository_ports::watch_status::WatchStatusRepository,
    };
    use ferrex_core::{
        database::repository_ports::watch_status::IdentifiedWatchStatusRepository,
        domain::watch::{
            BeginOrdinaryViewingRequest, OrdinaryViewingObservationRequest,
            OrdinaryViewingStartIntent, OrdinaryViewingTerminal,
        },
    };
    let (server, state, _temp, owner, auth) =
        app(&pool, "home_continue_origins").await?;
    let libs = Libraries::new();
    fixture::seed(&pool, libs, 6, 6, false).await?;
    permit(&state, owner, libs).await?;
    let channel = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO channels(id,owner_id,document) VALUES($1,$2,'{}')",
    )
    .bind(channel)
    .bind(owner)
    .execute(&pool)
    .await?;

    async fn origin(
        pool: &PgPool,
        owner: Uuid,
        channel: Option<Uuid>,
        key: String,
        media: MediaID,
        observed: bool,
        rebound: bool,
    ) -> Result<()> {
        // Rebinding a previously observed player clears its event sequence,
        // while its acknowledged duration and progress remain in the same viewing.
        sqlx::query("INSERT INTO watch_viewings(owner_id,viewing_id,canonical_media_key,media_id,progress_policy,channel_id,event_sequence,duration_ms) VALUES($1,$2,$3,$4,'ordinary',$5,$6,$7)")
            .bind(owner).bind(Uuid::now_v7()).bind(key).bind(serde_json::to_value(media)?)
            .bind(channel).bind((observed && !rebound).then_some(1_i64))
            .bind(observed.then_some(1_000_000_i64)).execute(pool).await?;
        Ok(())
    }
    for n in [2, 3, 5, 6] {
        fixture::movie_progress(
            &pool,
            owner,
            if n == 6 { movie_file(n) } else { id(n) },
            200.0,
            1000.0,
            100 + n as i64,
            0,
        )
        .await?;
        fixture::episode_progress(
            &pool,
            owner,
            n as i64,
            1,
            1000.0,
            1000.0,
            200 + n as i64,
            true,
            episode(n, 1),
        )
        .await?;
    }
    // The projection follows the write origin even for legacy clients without
    // viewing identities. Simulate the same shared writes as the ledger below.
    let mut shared = pool.begin().await?;
    sqlx::query("SET LOCAL ferrex.channel_progress='on'")
        .execute(&mut *shared)
        .await?;
    sqlx::query(
        "DELETE FROM user_watch_progress WHERE user_id=$1 AND media_uuid=$2",
    )
    .bind(owner)
    .bind(movie_file(6))
    .execute(&mut *shared)
    .await?;
    for n in [1, 2, 4, 6] {
        sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at)
                     VALUES($1,$2,0,390,1000,500000,500000) ON CONFLICT(user_id,media_uuid) DO UPDATE SET
                     position=390,last_watched=500000")
            .bind(owner).bind(id(n)).execute(&mut *shared).await?;
    }
    for (n, ep) in [(1, 1), (4, 1), (3, 2), (5, 2)] {
        sqlx::query("INSERT INTO user_episode_state(user_id,tmdb_series_id,season_number,episode_number,position,duration,last_watched,is_completed)
                     VALUES($1,$2,1,$3,1000,1000,600000,true)")
            .bind(owner).bind(1_000_000_i64+n).bind(ep as i16).execute(&mut *shared).await?;
    }
    shared.commit().await?;
    for n in [1, 2, 4, 6] {
        origin(
            &pool,
            owner,
            Some(channel),
            format!("v1:tmdb:movie:{n}"),
            movie(n),
            true,
            false,
        )
        .await?;
    }
    for (n, observed, rebound) in [(2, true, false), (6, true, true)] {
        origin(
            &pool,
            owner,
            None,
            format!("v1:tmdb:movie:{n}"),
            movie(n),
            observed,
            rebound,
        )
        .await?;
    }
    // Unobserved channel issuance cannot relabel existing ordinary progress.
    origin(
        &pool,
        owner,
        Some(channel),
        "v1:tmdb:movie:5".into(),
        movie(5),
        false,
        false,
    )
    .await?;
    for n in [1, 2, 4, 5] {
        origin(
            &pool,
            owner,
            Some(channel),
            format!("v1:tmdb:episode:{}:1:1", 1_000_000 + n),
            MediaID::Episode(EpisodeID(episode(n, 1))),
            true,
            false,
        )
        .await?;
    }
    for (n, observed) in [(2, true), (4, false), (5, true)] {
        origin(
            &pool,
            owner,
            None,
            format!("v1:tmdb:episode:{}:1:1", 1_000_000 + n),
            MediaID::Episode(EpisodeID(episode(n, 1))),
            observed,
            false,
        )
        .await?;
    }
    // A later channel episode must not erase either direct or legacy series
    // participation. The nominated Next Up episode itself has never been played.
    for n in [3, 5] {
        origin(
            &pool,
            owner,
            Some(channel),
            format!("v1:tmdb:episode:{}:1:2", 1_000_000 + n),
            MediaID::Episode(EpisodeID(episode(n, 2))),
            true,
            false,
        )
        .await?;
    }
    // Real ordinary Begin -> unknown-duration observation -> rebind must retain
    // direct origin even though the engine sequence is reset on the same viewing.
    // Use episode UUIDs: this Home fixture deliberately gives movies and series
    // colliding UUIDs, which the write-side alias cleanup correctly refuses.
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    let corpus = state
        .unit_of_work()
        .content_access
        .resolve_corpus(owner)
        .await?;
    let device = Uuid::now_v7();
    let begin = |media_id, resume_viewing_id| BeginOrdinaryViewingRequest {
        command_id: Uuid::now_v7(),
        media_id,
        resume_viewing_id,
        intent: OrdinaryViewingStartIntent::Resume,
    };
    let binding = watch
        .begin_ordinary_viewing_authorized(
            &corpus,
            device,
            &begin(MediaID::Episode(EpisodeID(episode(2, 1))), None),
        )
        .await?;
    watch
        .observe_ordinary_viewing_authorized(
            &corpus,
            device,
            binding.viewing_id,
            &OrdinaryViewingObservationRequest {
                command_id: Uuid::now_v7(),
                expected_viewing_revision: binding.revision,
                binding: binding.clone(),
                local_engine_generation: 1,
                event_sequence: 1,
                position_ms: 200_000,
                duration_ms: None,
                terminal: OrdinaryViewingTerminal::Heartbeat,
            },
        )
        .await?;
    let rebound = watch
        .begin_ordinary_viewing_authorized(
            &corpus,
            device,
            &begin(
                MediaID::Episode(EpisodeID(episode(2, 1))),
                Some(binding.viewing_id),
            ),
        )
        .await?;
    assert_eq!(rebound.viewing_id, binding.viewing_id);
    let retained: (Option<i64>, Option<i64>, i64) = sqlx::query_as(
        "SELECT event_sequence,duration_ms,position_ms FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(owner).bind(rebound.viewing_id).fetch_one(&pool).await?;
    assert_eq!(retained, (None, None, 200_000));
    // A real issued Begin increments revision without establishing direct playback.
    let unobserved = watch
        .begin_ordinary_viewing_authorized(
            &corpus,
            device,
            &begin(MediaID::Episode(EpisodeID(episode(4, 1))), None),
        )
        .await?;
    assert!(unobserved.revision > 0);
    // Equivalent retained unknown-duration channel/series origins exercise both
    // query paths without rewriting any ledger facts in production.
    sqlx::query("UPDATE watch_viewings SET event_sequence=NULL,duration_ms=NULL,position_ms=200000 WHERE owner_id=$1 AND ((channel_id IS NULL AND canonical_media_key=ANY($2)) OR (channel_id IS NOT NULL AND canonical_media_key=ANY($3)))")
        .bind(owner)
        .bind(vec!["v1:tmdb:episode:1000005:1:1"])
        .bind(vec!["v1:tmdb:movie:1", "v1:tmdb:episode:1000001:1:1"])
        .execute(&pool).await?;
    fixture::refresh(&pool).await?;
    let expected = [
        movie(2),
        movie(3),
        movie(5),
        movie(6),
        series(2),
        series(3),
        series(5),
        series(6),
    ]
    .into_iter()
    .collect::<std::collections::HashSet<_>>();
    // All readers agree on the direct targets, with or without channel cards.
    let indexed = read(
        &server,
        &auth,
        &request(vec![window(HomeRowKey::ContinueWatching, 0, 50)]),
    )
    .await;
    assert_eq!(indexed.windows[0].total, Some(expected.len() as u32));
    assert_eq!(
        ids(&indexed.windows[0])
            .into_iter()
            .collect::<std::collections::HashSet<_>>(),
        expected
    );
    for (s, ep) in [(2, 2), (3, 2), (5, 2), (6, 2)] {
        let card = indexed.windows[0]
            .members
            .iter()
            .find(|card| card.media_id == series(s))
            .unwrap();
        let playback = card.playback.as_ref().unwrap();
        assert_eq!(
            playback.media_id,
            MediaID::Episode(EpisodeID(episode(s, ep)))
        );
        assert_eq!(playback.hint, DiscoveryPlaybackHint::NextEpisode);
    }
    let response = server
        .get(v1::watch::CONTINUE)
        .add_header("authorization", &auth)
        .await;
    response.assert_status_ok();
    let json: Value = response.json();
    let ordinary: Vec<ferrex_core::domain::watch::ContinueWatchingItem> =
        serde_json::from_value(json["data"].clone())?;
    assert_eq!(
        ordinary
            .iter()
            .map(|card| match card.media_type {
                ferrex_model::VideoMediaType::Movie =>
                    MediaID::Movie(MovieID(card.card_media_id)),
                ferrex_model::VideoMediaType::Series =>
                    MediaID::Series(SeriesID(card.card_media_id)),
                other => panic!("unexpected continue type {other:?}"),
            })
            .collect::<std::collections::HashSet<_>>(),
        expected
    );
    let resumed_movie = ordinary
        .iter()
        .find(|item| {
            item.card_media_id == id(2)
                && item.media_type == ferrex_model::VideoMediaType::Movie
        })
        .unwrap();
    assert_eq!(
        (resumed_movie.position, resumed_movie.last_watched),
        (200.0, 102_000)
    );
    for (path, filtered) in [
        ("/api/v1/home", false),
        ("/api/v1/home?sources_version=2", false), // 9f8 source-aware client
        (
            "/api/v1/home?sources_version=2&channel_resume_version=1",
            true,
        ),
    ] {
        let response =
            server.get(path).add_header("authorization", &auth).await;
        response.assert_status_ok();
        let home = response
            .json::<ferrex_core::api::ApiResponse<
                ferrex_core::api::types::home::HomeResponse,
            >>()
            .data
            .unwrap();
        let cards = home
            .rows
            .iter()
            .find(|row| row.row_key == "continue_watching")
            .unwrap();
        assert_eq!(
            cards
                .items
                .iter()
                .map(|card| card.media_id)
                .collect::<std::collections::HashSet<_>>(),
            expected,
            "{path}"
        );
        if !filtered {
            assert!(home.continue_channel_ids.is_empty());
        }
    }
    for path in [
        "/api/v1/home?channel_resume_version=1",
        "/api/v1/home?sources_version=2&channel_resume_version=2",
    ] {
        server
            .get(path)
            .add_header("authorization", &auth)
            .await
            .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    }
    let discovery = server
        .get(v1::discovery::RESUME)
        .add_header("authorization", &auth)
        .await;
    discovery.assert_status_ok();
    let discovery: Value = discovery.json();
    assert_eq!(
        discovery["data"]["sections"][0]["items"]
            .as_array()
            .unwrap()
            .len(),
        expected.len()
    );
    let direct = PostgresWatchStatusRepository::new(pool.clone())
        .get_library_series_continue_watching(
            owner,
            LibraryId(libs.series),
            100,
        )
        .await?;
    assert_eq!(direct.len(), 4);
    assert!(direct.iter().any(|card| card.series_id == id(3)
        && card.action_episode_id == Some(episode(3, 2))));
    let global = PostgresWatchStatusRepository::new(pool.clone())
        .get_user_watch_state_authorized(&corpus)
        .await?;
    assert_eq!(global.in_progress[&id(2)].position, 390.0);
    // The channel consumed the old file alias in the global tables.
    // A later direct completion must retire that position from Resume.
    sqlx::query("INSERT INTO user_completed_media(user_id,media_uuid,media_type,completed_at) VALUES($1,$2,0,700000)")
        .bind(owner).bind(id(6)).execute(&pool).await?;
    sqlx::query(
        "DELETE FROM user_watch_progress WHERE user_id=$1 AND media_uuid=$2",
    )
    .bind(owner)
    .bind(id(6))
    .execute(&pool)
    .await?;
    let after = watch.get_continue_watching_authorized(&corpus, 50).await?;
    assert!(!after.iter().any(|item| {
        item.card_media_id == id(6)
            && item.media_type == ferrex_model::VideoMediaType::Movie
    }));
    Ok(())
}

/// The policy is part of the environment, which all tests of a process share.
/// So the test that needs another one runs in a process of its own.
#[test]
fn home_continue_follows_the_policy_in_the_environment() {
    let run = std::process::Command::new(
        std::env::current_exe().expect("path of the tests"),
    )
    .args([
        "--exact",
        "home_continue_uses_configured_policy_aliases_and_owned_episode_targets",
        "--ignored",
        "--nocapture",
    ])
    .env("FERREX_WATCH_COMPLETION_THRESHOLD", "0.8")
    .env("FERREX_WATCH_RESUME_MIN_POSITION_SECONDS", "120")
    .env("FERREX_WATCH_RESUME_MIN_PROGRESS_RATIO", "0.1")
    .env("FERREX_WATCH_RESUME_MIN_REMAINING_SECONDS", "90")
    .output()
    .expect("start the tests again");
    let said = String::from_utf8_lossy(&run.stdout);
    assert!(
        run.status.success() && said.contains("1 passed"),
        "{said}{}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "home_continue_follows_the_policy_in_the_environment runs it"]
async fn home_continue_uses_configured_policy_aliases_and_owned_episode_targets(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _temp, owner, auth) =
        app(&pool, "home_rows_continue").await?;
    let libs = Libraries::new();
    fixture::seed(&pool, libs, 12, 6, false).await?;
    permit(&state, owner, libs).await?;
    let policy = WatchResumePolicy {
        completion_threshold: 0.8,
        resume_min_position_seconds: 120.0,
        resume_min_progress_ratio: 0.1,
        resume_min_remaining_seconds: 90.0,
    };
    assert_eq!(
        WatchResumePolicy::from_env(),
        policy,
        "home_continue_follows_the_policy_in_the_environment sets these values"
    );
    for (key, pos, dur, last, kind) in [
        (id(1), 150.0, 1000.0, 100, 0),
        (movie_file(1), 160.0, 1000.0, 110, 0),
        (id(2), 180.0, 1000.0, 110, 0),
        (movie_file(2), 800.0, 1000.0, 120, 0),
        (movie_file(3), 120.0, 1000.0, 115, 0),
        (id(4), 119.99, 1000.0, 500, 0),
        (id(5), 100.0, 1000.0, 500, 0),
        (id(6), 150.0, 200.0, 500, 0),
        (id(7), 800.0, 1000.0, 500, 0),
        (id(8), f32::NAN, 1000.0, 500, 0),
        (id(9), 200.0, 1000.0, 500, 3),
        (id(10), 200.0, f32::INFINITY, 500, 0),
        (id(11), 120.0, 1200.0, 105, 0),
        (id(12), 200.0, 1000.0, 500, 0),
        (id(900_000), 200.0, 1000.0, 9999, 0),
    ] {
        fixture::movie_progress(&pool, owner, key, pos, dur, last, kind)
            .await?;
    }
    sqlx::query("UPDATE media_files SET is_available=false WHERE id=$1")
        .bind(movie_file(12))
        .execute(&pool)
        .await?;
    for (s, ep, pos, dur, last, completed) in [
        (1, 1, 150.0, 1000.0, 200, false),
        (1, 3, 175.0, 1000.0, 200, false),
        (1, 2, 1000.0, 1000.0, 300, true),
        (2, 2, 1000.0, 1000.0, 250, true),
        (3, 1, 1000.0, 1000.0, 500, true),
        (3, 2, 1000.0, 1000.0, 501, true),
        (3, 3, 1000.0, 1000.0, 502, true),
        (4, 1, 800.0, 1000.0, 900, false),
        (5, 1, 1000.0, 1000.0, 230, true),
        (5, 2, 200.0, 1000.0, 240, false),
        (6, 1, 1000.0, 1000.0, 600, true),
    ] {
        fixture::episode_progress(
            &pool,
            owner,
            s,
            ep,
            pos,
            dur,
            last,
            completed,
            id(900_000),
        )
        .await?;
    }
    sqlx::query("UPDATE media_files SET is_available=false WHERE id=$1")
        .bind(episode_file(5, 2))
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE media_files SET library_id=$1 WHERE id=$2")
        .bind(libs.hidden)
        .bind(episode_file(6, 2))
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE media_files SET tombstoned_at=now() WHERE id=$1")
        .bind(episode_file(6, 3))
        .execute(&pool)
        .await?;
    fixture::refresh(&pool).await?;
    let body = request(vec![window(HomeRowKey::ContinueWatching, 0, 50)]);
    let result = read(&server, &auth, &body).await;
    assert_eq!(result.windows[0].total, Some(6));
    assert_eq!(
        ids(&result.windows[0]),
        vec![
            series(1),
            series(2),
            series(5),
            movie(3),
            movie(1),
            movie(11)
        ]
    );
    let members = &result.windows[0].members;
    // Interior, trailing, past-the-end and counts-only Continue windows all
    // report the same exact total and the matching slice of the full row.
    for (start, limit) in
        [(2u32, 2u16), (5, 20), (6, 20), (60, 20), (0, 0), (4, 0)]
    {
        let windowed = read(
            &server,
            &auth,
            &request(vec![window(HomeRowKey::ContinueWatching, start, limit)]),
        )
        .await;
        let row = &windowed.windows[0];
        assert_eq!(row.total, Some(6), "start {start} limit {limit}");
        assert_eq!(row.state, HomeRowWindowState::Ready);
        let from = (start as usize).min(members.len());
        let to = (from + usize::from(limit)).min(members.len());
        assert_eq!(
            row.members,
            members[from..to],
            "start {start} limit {limit}"
        );
    }
    for (index, s, ep, hint) in [
        (0, 1, 1, DiscoveryPlaybackHint::Resume),
        (1, 2, 1, DiscoveryPlaybackHint::NextEpisode),
        (2, 5, 3, DiscoveryPlaybackHint::NextEpisode),
    ] {
        let playback = members[index].playback.as_ref().unwrap();
        assert_eq!(
            playback.media_id,
            MediaID::Episode(EpisodeID(episode(s, ep)))
        );
        assert_eq!(playback.parent_series_id, Some(SeriesID(id(s))));
        assert_eq!(playback.library_id, LibraryId(libs.series));
        assert_eq!(playback.hint, hint);
        assert_ne!(playback.media_id, members[index].media_id);
        assert!(members[index].watch.is_some());
    }
    assert_eq!(
        members[0]
            .watch
            .as_ref()
            .unwrap()
            .last_watched_epoch_seconds,
        Some(300)
    );
    assert_eq!(
        members[0]
            .playback
            .as_ref()
            .unwrap()
            .resume_position_seconds,
        Some(150.0)
    );
    assert_eq!(
        members[1]
            .playback
            .as_ref()
            .unwrap()
            .resume_position_seconds,
        None
    );
    assert_eq!(
        members[4]
            .playback
            .as_ref()
            .unwrap()
            .resume_position_seconds,
        Some(160.0)
    );
    assert_eq!(members[4].media_id, movie(1));
    assert_eq!(
        members[0].media_id,
        series(1),
        "typed UUID collision must retain both cards"
    );
    let corpus = state
        .unit_of_work()
        .content_access
        .resolve_corpus(owner)
        .await?;
    let encoded = home_rows::prepare(
        &pool,
        &corpus,
        body.clone(),
        policy,
        tokio::time::Instant::now() + Duration::from_secs(5),
    )
    .await?;
    let direct: Value = serde_json::from_slice(&encoded)?;
    let direct: ReadHomeRowsResponse =
        serde_json::from_value(direct["data"].clone())?;
    assert_eq!(
        direct.windows[0].members,
        members.clone(),
        "configured handler policy and connection-scoped executor agree"
    );
    fixture::movie_progress(&pool, owner, id(1), 175.0, 1000.0, 110, 0).await?;
    let tied = read(&server, &auth, &body).await;
    assert_eq!(
        tied.windows[0]
            .members
            .iter()
            .find(|m| m.media_id == movie(1))
            .unwrap()
            .playback
            .as_ref()
            .unwrap()
            .resume_position_seconds,
        Some(175.0),
        "equal-activity logical alias wins deterministically"
    );
    sqlx::query("UPDATE season_references SET library_id=$1 WHERE id=$2")
        .bind(libs.hidden)
        .bind(fixture::season(5))
        .execute(&pool)
        .await?;
    fixture::refresh(&pool).await?;
    let moved = read(&server, &auth, &body).await;
    assert_eq!(moved.windows[0].total, Some(5));
    assert!(
        !ids(&moved.windows[0]).contains(&series(5)),
        "a foreign season owner cannot authorize an Episode target"
    );
    sqlx::query("UPDATE episode_references SET season_id=$1 WHERE id=$2")
        .bind(fixture::season(2))
        .bind(episode(1, 1))
        .execute(&pool)
        .await?;
    fixture::refresh(&pool).await?;
    let mismatched = read(&server, &auth, &body).await;
    assert_eq!(
        mismatched.windows[0]
            .members
            .iter()
            .find(|m| m.media_id == series(1))
            .unwrap()
            .playback
            .as_ref()
            .unwrap()
            .media_id,
        MediaID::Episode(EpisodeID(episode(1, 3)))
    );
    println!(
        "HOME_ROWS_CONTINUE_EVIDENCE {}",
        json!({"configured_policy":true,"latest_alias_before_eligibility":true,"logical_alias_tie":true,"legacy_file_id":true,"finite_thresholds":true,"series_card_episode_target_typed_collision":true,"resume_before_next_after_completed_history":true,"first_incomplete_not_after_last_completed":true,"all_completed_unavailable_tombstoned_wrong_owner_excluded":true,"stale_last_media_uuid_ignored":true,"actual_season_and_parent_relationships":true})
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_continue_factual_changes_advance_epochs_and_noops_stay_neutral(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _temp, owner, auth) =
        app(&pool, "home_rows_epochs").await?;
    let libs = Libraries::new();
    fixture::seed(&pool, libs, 3, 2, false).await?;
    permit(&state, owner, libs).await?;
    for ep in [1, 3] {
        fixture::episode_progress(
            &pool,
            owner,
            1,
            ep,
            200.0,
            1000.0,
            200,
            false,
            id(900_000),
        )
        .await?;
    }
    fixture::refresh(&pool).await?;
    let body = request(vec![window(HomeRowKey::ContinueWatching, 0, 5)]);
    let first = read(&server, &auth, &body).await;
    // Replay the actual additive migration against an owned predecessor
    // function/trigger set, then roll it back. Existing publication storage
    // survives and both pre-adoption epochs retire exactly once.
    let mut adoption = pool.begin().await?;
    sqlx::raw_sql("DROP TRIGGER catalog_index_episode_watch_insert ON user_episode_state; DROP TRIGGER catalog_index_episode_watch_update ON user_episode_state; DROP TRIGGER catalog_index_episode_watch_delete ON user_episode_state; DROP FUNCTION catalog_index_invalidate_episode_watch();").execute(&mut *adoption).await?;
    let predecessor = include_str!(
        "../../ferrex-core/migrations/047_home_poster_projection.sql"
    );
    let start = predecessor
        .find("CREATE OR REPLACE FUNCTION catalog_index_invalidate()")
        .unwrap();
    let end =
        start + predecessor[start..].find("END $$;").unwrap() + "END $$;".len();
    // 048 retains the 047 classifications but advances the dirty-column
    // protocol. Replay the actual predecessor, including that transformation.
    let predecessor = predecessor[start..end]
        .replace(
            "catalog_index_dirty(library_id,generation)",
            "catalog_index_dirty(library_id,source_revision)",
        )
        .replace(
            "SET generation=EXCLUDED.generation",
            "SET source_revision=EXCLUDED.source_revision",
        );
    sqlx::raw_sql(&predecessor).execute(&mut *adoption).await?;
    let ready_before:Value=sqlx::query_scalar("SELECT coalesce(jsonb_agg(to_jsonb(r) ORDER BY library_id),'[]'::jsonb) FROM catalog_index_ready r").fetch_one(&mut *adoption).await?;
    sqlx::raw_sql(include_str!(
        "../../ferrex-core/migrations/049_home_continue_fences.sql"
    ))
    .execute(&mut *adoption)
    .await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT sequence FROM catalog_index_state"
        )
        .fetch_one(&mut *adoption)
        .await?,
        first.stamp.catalog_sequence + 1
    );
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT sequence FROM catalog_index_watch_sequence WHERE account_id=$1").bind(owner).fetch_one(&mut *adoption).await?,first.stamp.watch_sequence+1);
    let ready_after:Value=sqlx::query_scalar("SELECT coalesce(jsonb_agg(to_jsonb(r) ORDER BY library_id),'[]'::jsonb) FROM catalog_index_ready r").fetch_one(&mut *adoption).await?;
    assert_eq!(
        ready_after, ready_before,
        "049 must not retire projection storage or demand a rich rebuild"
    );
    adoption.rollback().await?;
    assert_eq!(
        first.windows[0].members[0]
            .playback
            .as_ref()
            .unwrap()
            .media_id,
        MediaID::Episode(EpisodeID(episode(1, 1)))
    );
    // These new assertions intentionally require the reviewed additive Home
    // fence dependency; the old047 input set cannot pass them.
    sqlx::query(
        "UPDATE episode_references SET discovered_at='2019-01-01' WHERE id=$1",
    )
    .bind(episode(1, 3))
    .execute(&pool)
    .await?;
    let sequence: i64 =
        sqlx::query_scalar("SELECT sequence FROM catalog_index_state")
            .fetch_one(&pool)
            .await?;
    assert!(
        sequence > first.stamp.catalog_sequence,
        "Continue target-order changes need a catalog epoch"
    );
    let dirty = read(&server, &auth, &body).await;
    assert_eq!(dirty.windows[0].state, HomeRowWindowState::Preparing);
    fixture::refresh(&pool).await?;
    let mut expected = body.clone();
    expected.expected = Some(first.stamp);
    error(
        send(&server, &auth, &expected).await,
        StatusCode::CONFLICT,
        HOME_ROWS_CHANGED,
    );
    let newer = read(&server, &auth, &body).await;
    assert_eq!(
        newer.windows[0].members[0]
            .playback
            .as_ref()
            .unwrap()
            .media_id,
        MediaID::Episode(EpisodeID(episode(1, 3)))
    );
    sqlx::query("UPDATE episode_references SET discovered_at=discovered_at,updated_at=now() WHERE id=$1").bind(episode(1,3)).execute(&pool).await?;
    sqlx::query(
        "UPDATE user_episode_state SET last_media_uuid=$1 WHERE user_id=$2",
    )
    .bind(id(123456))
    .bind(owner)
    .execute(&pool)
    .await?;
    let noop = read(&server, &auth, &body).await;
    assert_eq!(
        noop.stamp, newer.stamp,
        "maintenance and last_media_uuid are not Continue authority"
    );
    fixture::episode_progress(
        &pool,
        owner,
        1,
        3,
        250.0,
        1000.0,
        201,
        false,
        id(123456),
    )
    .await?;
    let mut expected = body.clone();
    expected.expected = Some(newer.stamp);
    error(
        send(&server, &auth, &expected).await,
        StatusCode::CONFLICT,
        HOME_ROWS_CHANGED,
    );
    let progress = read(&server, &auth, &body).await;
    assert!(progress.stamp.watch_sequence > noop.stamp.watch_sequence);
    assert_eq!(
        progress.windows[0].members[0]
            .playback
            .as_ref()
            .unwrap()
            .resume_position_seconds,
        Some(250.0)
    );
    sqlx::query(
        "DELETE FROM user_episode_state WHERE user_id=$1 AND episode_number=3",
    )
    .bind(owner)
    .execute(&pool)
    .await?;
    let deleted = read(&server, &auth, &body).await;
    assert!(deleted.stamp.watch_sequence > progress.stamp.watch_sequence);
    assert_eq!(
        deleted.windows[0].members[0]
            .playback
            .as_ref()
            .unwrap()
            .media_id,
        MediaID::Episode(EpisodeID(episode(1, 1)))
    );
    fixture::episode_progress(
        &pool,
        owner,
        1,
        3,
        250.0,
        1000.0,
        201,
        false,
        id(123456),
    )
    .await?;
    let inserted = read(&server, &auth, &body).await;
    assert!(inserted.stamp.watch_sequence > deleted.stamp.watch_sequence);
    let (other, _) =
        common::create_test_account(&server, &state, "home_rows_moved_account")
            .await?;
    let other_before: i64 = sqlx::query_scalar(
        "SELECT sequence FROM catalog_index_watch_sequence WHERE account_id=$1",
    )
    .bind(other)
    .fetch_one(&pool)
    .await?;
    sqlx::query("UPDATE user_episode_state SET user_id=$1 WHERE user_id=$2 AND episode_number=3").bind(other).bind(owner).execute(&pool).await?;
    let moved = read(&server, &auth, &body).await;
    let other_after: i64 = sqlx::query_scalar(
        "SELECT sequence FROM catalog_index_watch_sequence WHERE account_id=$1",
    )
    .bind(other)
    .fetch_one(&pool)
    .await?;
    assert!(moved.stamp.watch_sequence > inserted.stamp.watch_sequence);
    assert!(
        other_after > other_before,
        "account move must invalidate old and new accounts"
    );
    sqlx::query("UPDATE user_episode_state SET position=position,duration=duration,last_watched=last_watched,is_completed=is_completed WHERE user_id=$1").bind(owner).execute(&pool).await?;
    assert_eq!(
        read(&server, &auth, &body).await.stamp,
        moved.stamp,
        "same-account factual no-op is neutral"
    );
    // Each key/relationship scalar newly read by Continue must invalidate its
    // Series owner, even when the generic scalar projection is unchanged.
    for (table, column, changed, original, target) in [
        (
            "episode_references",
            "tmdb_series_id",
            "1000002",
            "1000001",
            episode(1, 1),
        ),
        (
            "episode_references",
            "season_number",
            "2",
            "1",
            episode(1, 1),
        ),
        (
            "episode_references",
            "episode_number",
            "4",
            "1",
            episode(1, 1),
        ),
        (
            "episode_references",
            "season_id",
            "'00000000-0000-0000-0000-000000030d42'::uuid",
            "'00000000-0000-0000-0000-000000030d41'::uuid",
            episode(1, 1),
        ),
        (
            "season_references",
            "tmdb_series_id",
            "1000002",
            "1000001",
            fixture::season(1),
        ),
        (
            "season_references",
            "season_number",
            "2",
            "1",
            fixture::season(1),
        ),
    ] {
        let before: i64 =
            sqlx::query_scalar("SELECT sequence FROM catalog_index_state")
                .fetch_one(&pool)
                .await?;
        sqlx::query(&format!(
            "UPDATE {table} SET {column}={changed} WHERE id=$1"
        ))
        .bind(target)
        .execute(&pool)
        .await?;
        let after: i64 =
            sqlx::query_scalar("SELECT sequence FROM catalog_index_state")
                .fetch_one(&pool)
                .await?;
        assert!(after > before, "missing invalidation for {table}.{column}");
        assert_eq!(
            read(&server, &auth, &body).await.windows[0].state,
            HomeRowWindowState::Preparing
        );
        sqlx::query(&format!(
            "UPDATE {table} SET {column}={original} WHERE id=$1"
        ))
        .bind(target)
        .execute(&pool)
        .await?;
        fixture::refresh(&pool).await?;
    }
    println!(
        "HOME_ROWS_EPOCH_EVIDENCE {}",
        json!({"episode_discovery_key_and_season_inputs_fenced":true,"episode_state_insert_update_delete_advance_watch_epoch":true,"account_move_invalidates_both_accounts":true,"last_media_uuid_and_same_account_factual_noops_neutral":true,"expected_stamp_rejects_changed_target_or_progress":true})
    );
    Ok(())
}

async fn wait_query(pool: &PgPool, pattern: &str, count: i64) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(2),async {
        loop {
            let waiting:i64=sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE $1").bind(pattern).fetch_one(pool).await?;
            if waiting>=count {return Ok::<_,anyhow::Error>(())}
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.map_err(|_|anyhow::anyhow!("missing barrier {pattern}, count {count}"))?
}

// A lock test needs its blocker, observer and writers at the same time.
// SQLx shares a connection limit across test databases. Under parallel
// load the two controls can take the last permits before any writer starts.
async fn run_lock_test(
    options: sqlx::postgres::PgConnectOptions,
    case: impl AsyncFnOnce(PgPool) -> Result<()>,
) -> Result<()> {
    use futures_util::FutureExt;
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(8)
        .connect_with(options)
        .await?;
    let result = std::panic::AssertUnwindSafe(case(pool.clone()))
        .catch_unwind()
        .await;
    pool.close().await;
    match result {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_episode_trigger_serializes_existing_opposite_order_watch_writers(
    _pool_options: sqlx::postgres::PgPoolOptions,
    connect_options: sqlx::postgres::PgConnectOptions,
) -> Result<()> {
    run_lock_test(connect_options, watch_writer_order).await
}

async fn watch_writer_order(pool: PgPool) -> Result<()> {
    use ferrex_core::domain::watch::{EpisodeKey, UpdateProgressRequest};
    use ferrex_model::VideoMediaType;
    let (server, state, _temp, owner, auth) =
        app(&pool, "home_rows_write_order").await?;
    let libs = Libraries::new();
    fixture::seed(&pool, libs, 3, 2, false).await?;
    permit(&state, owner, libs).await?;
    fixture::refresh(&pool).await?;
    let key = EpisodeKey {
        tmdb_series_id: 1_000_001,
        season_number: 1,
        episode_number: 1,
    };
    let concrete = episode(1, 1);
    fixture::movie_progress(&pool, owner, concrete, 200.0, 1000.0, 500, 3)
        .await?;
    fixture::episode_progress(
        &pool, owner, 1, 1, 200.0, 1000.0, 500, false, concrete,
    )
    .await?;
    let body = request(vec![window(HomeRowKey::ContinueWatching, 0, 5)]);
    let before = read(&server, &auth, &body).await;
    let watch = state.unit_of_work().watch_status.clone();
    let mut blocker = pool.begin().await?;
    sqlx::query("SELECT media_uuid FROM user_watch_progress WHERE user_id=$1 AND media_uuid=$2 FOR UPDATE").bind(owner).bind(concrete).execute(&mut *blocker).await?;
    // Series-unwatched writes identity first; ordinary progress writes progress
    // first. Pause the former at progress after it acquired the account gate.
    let clear = watch.mark_series_unwatched(owner, key.tmdb_series_id);
    let writes = async {
        wait_query(&pool, "%DELETE FROM user_watch_progress%", 1).await?;
        let progress = UpdateProgressRequest {
            media_id: concrete,
            media_type: VideoMediaType::Episode,
            position: 220.0,
            duration: 1000.0,
            episode: Some(key.clone()),
            last_media_uuid: Some(concrete),
        };
        let regular = watch.update_watch_progress(owner, &progress);
        let identity = watch.upsert_episode_identity_progress(
            owner,
            &key,
            230.0,
            1000.0,
            Some(concrete),
        );
        let release = async {
            wait_query(&pool,"SELECT sequence FROM catalog_index_watch_sequence WHERE account_id=$1 FOR UPDATE",2).await?;
            blocker.commit().await?;
            Ok::<_, anyhow::Error>(())
        };
        let (regular, identity, release) =
            tokio::join!(regular, identity, release);
        regular?;
        identity?;
        release?;
        Ok::<_, anyhow::Error>(())
    };
    let (clear, writes) = tokio::time::timeout(Duration::from_secs(4), async {
        tokio::join!(clear, writes)
    })
    .await?;
    clear?;
    writes?;
    let after = read(&server, &auth, &body).await;
    assert!(after.stamp.watch_sequence > before.stamp.watch_sequence);
    assert_eq!(after.windows[0].total, Some(1));
    assert_eq!(
        after.windows[0].members[0]
            .playback
            .as_ref()
            .unwrap()
            .media_id,
        MediaID::Episode(EpisodeID(concrete))
    );
    watch.mark_episode_completed(owner, &key).await?;
    let completed = read(&server, &auth, &body).await;
    assert!(completed.stamp.watch_sequence > after.stamp.watch_sequence);
    assert_eq!(
        completed.windows[0].members[0]
            .playback
            .as_ref()
            .unwrap()
            .hint,
        DiscoveryPlaybackHint::NextEpisode
    );
    watch.clear_episode_state(owner, &key).await?;
    let cleared = read(&server, &auth, &body).await;
    assert!(cleared.stamp.watch_sequence > completed.stamp.watch_sequence);
    assert_eq!(cleared.windows[0].state, HomeRowWindowState::Empty);
    println!(
        "HOME_ROWS_WATCH_WRITE_ORDER_EVIDENCE {}",
        json!({"existing_identity_first_and_progress_first_writers_serialize_before_mutation":true,"regular_and_direct_identity_updates_complete_without_deadlock":true,"explicit_episode_complete_and_clear_advance_epoch":true,"owner_fk_before_watch_gate":true})
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_rows_linearize_with_save_catalog_episode_watch_and_revocation_observed(
    _pool_options: sqlx::postgres::PgPoolOptions,
    connect_options: sqlx::postgres::PgConnectOptions,
) -> Result<()> {
    run_lock_test(connect_options, home_rows_fence_case_observed).await
}

#[derive(sqlx::FromRow, serde::Serialize)]
struct FenceActivity {
    pid: i32,
    query: Option<String>,
    state: Option<String>,
    wait_type: Option<String>,
    wait_event: Option<String>,
    blocking_pids: Vec<i32>,
    holds_watch_share: bool,
    matches_pattern: bool,
}

async fn observed_fence_barrier(
    observer: &mut sqlx::PgConnection,
    pool: &PgPool,
    phase: &str,
    pattern: &str,
    count: usize,
    expected_blockers: &[i32],
) -> Result<Vec<FenceActivity>> {
    let mut last = Vec::<FenceActivity>::new();
    let outcome = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            // Both readers must wait for the actual projection lock.
            // The catalog SELECT list alone can exceed PostgreSQL's
            // activity text limit before the FROM clause appears.
            last = sqlx::query_as::<_, FenceActivity>(
                r#"SELECT a.pid,a.query,a.state,a.wait_event_type AS wait_type,
                          a.wait_event,pg_blocking_pids(a.pid) AS blocking_pids,
                          EXISTS (
                              SELECT FROM pg_locks w
                              WHERE w.pid=a.pid AND w.locktype='relation'
                                AND w.relation='catalog_index_watch_sequence'::regclass
                                AND w.mode='RowShareLock' AND w.granted
                          ) AS holds_watch_share,
                          CASE WHEN $2 THEN EXISTS (
                              SELECT FROM pg_locks l
                              WHERE l.pid=a.pid AND l.locktype='relation'
                                AND l.relation='catalog_index_entries'::regclass
                                AND l.mode='AccessShareLock' AND NOT l.granted
                          ) ELSE coalesce(a.query LIKE $1,false) END AS matches_pattern
                   FROM pg_stat_activity a
                   WHERE a.datname=current_database() AND a.pid<>pg_backend_pid()
                   ORDER BY a.pid"#,
            )
            .bind(pattern)
            .bind(phase == "readers")
            .fetch_all(&mut *observer)
            .await?;
            if last.iter().filter(|r| r.matches_pattern && r.wait_type.as_deref()==Some("Lock")).count() >= count {
                return Ok::<_,anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await;
    // Emit the actual last snapshot before returning or unwinding controls.
    let record = json!({"phase":phase,"pattern":pattern,"required_waiters":count,"expected_blocker_pids":expected_blockers,"configured_pool_connections":pool.options().get_max_connections(),"pool_size":pool.size(),"pool_idle":pool.num_idle(),"actual_activity":&last,"barrier_observed":matches!(&outcome,Ok(Ok(())))});
    println!("HOME_ROWS_FENCE_BARRIER_EVIDENCE {}", record);
    if let Ok(base) = std::env::var("FERREX_HOME_FENCE_EVIDENCE") {
        std::fs::write(
            format!("{base}-{phase}.json"),
            serde_json::to_vec_pretty(&record)?,
        )?;
    }
    outcome.map_err(|_| {
        anyhow::anyhow!(
            "missing observed barrier {phase}: {pattern}, count {count}"
        )
    })??;
    let matched = last
        .into_iter()
        .filter(|r| r.matches_pattern && r.wait_type.as_deref() == Some("Lock"))
        .collect::<Vec<_>>();
    assert!(
        matched.iter().all(|r| r
            .blocking_pids
            .iter()
            .any(|pid| expected_blockers.contains(pid))),
        "{phase} waiters must be blocked by the captured response/control backends"
    );
    Ok(matched)
}

async fn home_rows_fence_case_observed(pool: PgPool) -> Result<()> {
    let (server, state, _temp, owner, auth) =
        app(&pool, "home_rows_fences").await?;
    let libs = Libraries::new();
    fixture::seed(&pool, libs, 12, 6, false).await?;
    permit(&state, owner, libs).await?;
    fixture::refresh(&pool).await?;
    let body = request(vec![
        window(HomeRowKey::RecentlyAddedMovies, 0, 5),
        window(HomeRowKey::ContinueWatching, 0, 5),
    ]);
    let before = read(&server, &auth, &body).await;
    let browse=server.post(v1::libraries::ALL_INDICES).add_header("authorization",&auth).json(&json!({"schema_version":1,"request_id":Uuid::now_v7(),"filters":{"genres":[],"sort":"title","order":"ascending"},"expected":null})).await;
    browse.assert_status_ok();
    let browse = browse.json::<Value>()["data"].clone();
    let save = json!({"schema_version":1,"operation_id":Uuid::now_v7(),"title":"Home fence Save","input":{"kind":"expression","query":browse["normalized_query"]},"expected_observation":browse["observation"]});
    let collections: i64 =
        sqlx::query_scalar("SELECT count(*) FROM collection_definitions")
            .fetch_one(&pool)
            .await?;
    assert_eq!(pool.options().get_max_connections(), 8);
    // Reserve observation capacity before any response/writer can hold a slot.
    let mut observer = pool.acquire().await?;
    let observer_context: (i32, String, Option<String>) = sqlx::query_as(
        "SELECT pg_backend_pid(),current_database(),current_schema()",
    )
    .fetch_one(&mut *observer)
    .await?;
    let mut blocker = pool.begin().await?;
    let blocker_context: (i32, String, Option<String>) = sqlx::query_as(
        "SELECT pg_backend_pid(),current_database(),current_schema()",
    )
    .fetch_one(&mut *blocker)
    .await?;
    assert_eq!(observer_context.1, blocker_context.1);
    assert_eq!(observer_context.2, blocker_context.2);
    assert_ne!(observer_context.0, blocker_context.0);
    println!(
        "HOME_ROWS_FENCE_CONTROL_EVIDENCE {}",
        json!({"pool_connections":8,"observer_pid":observer_context.0,"blocker_pid":blocker_context.0,"database":observer_context.1,"schema":observer_context.2})
    );
    sqlx::query("LOCK TABLE catalog_index_entries IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocker)
        .await?;
    let home = send(&server, &auth, &body);
    let save_request = server
        .post(v1::collections::BROWSE_CREATE)
        .add_header("authorization", &auth)
        .json(&save);
    let save = async {
        // Both readers lock the watch sequence FOR SHARE. PostgreSQL can
        // report just the first transaction the episode writer waits on.
        // Let Home acquire it first so we can check its specific backend.
        wait_query(&pool, "%FROM catalog_index_entries e%", 1).await?;
        Ok::<_, anyhow::Error>(save_request.await)
    };
    let writes = async {
        // Both readers have reached the shared projection after capturing
        // authority/catalog; Home also holds its account watch fence.
        let readers = observed_fence_barrier(
            &mut observer,
            &pool,
            "readers",
            "catalog_index_entries AccessShareLock",
            2,
            &[blocker_context.0],
        )
        .await?;
        let home_readers = readers.iter().filter(|r|r.query.as_deref().unwrap_or("").trim_start().starts_with("SELECT count(*) AS \"count!\" FROM catalog_index_entries e JOIN catalog_index_ready r ")).collect::<Vec<_>>();
        assert_eq!(
            home_readers.len(),
            1,
            "identify the actual Home count backend before requiring its watch fence"
        );
        // Save and Home now both take FOR SHARE on the owner's watch
        // sequence. PostgreSQL can report just the first transaction that
        // a writer waits for. Check both readers' locks independently.
        assert!(
            readers.iter().all(|r| r.holds_watch_share),
            "Home and Save must each hold the watch fence"
        );
        let reader_pids = readers.iter().map(|r| r.pid).collect::<Vec<_>>();
        let catalog = sqlx::query(
            "UPDATE movie_references SET title='After Home fence' WHERE id=$1",
        )
        .bind(id(1))
        .execute(&pool);
        let episode = fixture::episode_progress(
            &pool,
            owner,
            1,
            1,
            200.0,
            1000.0,
            500,
            false,
            id(900_000),
        );
        let revoke = async {
            state
                .unit_of_work()
                .content_access
                .update_policy(
                    owner,
                    owner,
                    UpdateContentAccessRequest {
                        expected_revision: 2,
                        all_libraries: false,
                        library_ids: vec![],
                    },
                )
                .await?;
            Ok::<_, anyhow::Error>(())
        };
        let release = async {
            observed_fence_barrier(
                &mut observer,
                &pool,
                "movie",
                "UPDATE movie_references%",
                1,
                &reader_pids,
            )
            .await?;
            observed_fence_barrier(
                &mut observer,
                &pool,
                "episode",
                "INSERT INTO user_episode_state%",
                1,
                &reader_pids,
            )
            .await?;
            observed_fence_barrier(
                &mut observer,
                &pool,
                "policy",
                "SELECT revision FROM account_content_policies%",
                1,
                &reader_pids,
            )
            .await?;
            blocker.commit().await?;
            Ok::<_, anyhow::Error>(())
        };
        let (catalog, episode, revoke, release) =
            tokio::join!(catalog, episode, revoke, release);
        catalog?;
        episode?;
        revoke?;
        release?;
        Ok::<_, anyhow::Error>(())
    };
    let (home, save, writes) =
        tokio::time::timeout(Duration::from_secs(4), async {
            tokio::join!(home, save, writes)
        })
        .await?;
    writes?;
    home.assert_status_ok();
    save?.assert_status_ok();
    let data: ReadHomeRowsResponse =
        serde_json::from_value(home.json::<Value>()["data"].clone())?;
    assert_eq!(data.stamp, before.stamp);
    assert_eq!(data.windows[1].state, HomeRowWindowState::Empty);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM collection_definitions"
        )
        .fetch_one(&pool)
        .await?,
        collections + 1
    );
    let after = read(&server, &auth, &body).await;
    assert!(
        after
            .windows
            .iter()
            .all(|r| r.state == HomeRowWindowState::Empty)
    );
    assert!(after.stamp.policy_revision > before.stamp.policy_revision);
    assert!(after.stamp.catalog_sequence > before.stamp.catalog_sequence);
    assert!(after.stamp.watch_sequence > before.stamp.watch_sequence);
    println!(
        "HOME_ROWS_FENCE_EVIDENCE {}",
        json!({"home_and_atomic_save_complete_before_revocation":true,"catalog_and_episode_watch_writers_wait_for_response_fence":true,"captured_old_epoch_complete":true,"subsequent_authority_revoked":true})
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_rows_bound_timeout_bytes_and_recover_failed_window_transactions(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _temp, owner, auth) =
        app(&pool, "home_rows_bounds").await?;
    let libs = Libraries::new();
    fixture::seed(&pool, libs, 50, 3, false).await?;
    permit(&state, owner, libs).await?;
    fixture::refresh(&pool).await?;
    // Corrupt one owned fixture scalar solely to exercise PostgreSQL's aborted
    // transaction state. A recovered Failed window may coexist with Ready.
    sqlx::query("UPDATE catalog_index_entries SET rating=1e100 WHERE kind='movie' AND media_id=$1").bind(id(1)).execute(&pool).await?;
    let mut bad = library(libs.movies, HomeLibraryMediaKind::Movie, 1);
    bad.query = Some(query(SortBy::Rating, SortOrder::Ascending));
    let result = read(
        &server,
        &auth,
        &request(vec![bad, window(HomeRowKey::RecentlyAddedSeries, 0, 2)]),
    )
    .await;
    assert_eq!(result.windows[0].state, HomeRowWindowState::Failed);
    assert_eq!(result.windows[1].state, HomeRowWindowState::Ready);
    assert_eq!(result.windows[1].members.len(), 2);
    let huge = "\u{0001}".repeat(1000);
    sqlx::query("UPDATE movie_references SET title=$1 WHERE library_id=$2")
        .bind(&huge)
        .bind(libs.movies)
        .execute(&pool)
        .await?;
    fixture::refresh(&pool).await?;
    let counts = request(vec![window(HomeRowKey::RecentlyAddedMovies, 0, 0)]);
    let result = read(&server, &auth, &counts).await;
    assert_eq!(result.windows[0].total, Some(50));
    assert!(result.windows[0].members.is_empty());
    error(
        send(
            &server,
            &auth,
            &request(vec![window(HomeRowKey::RecentlyAddedMovies, 0, 50)]),
        )
        .await,
        StatusCode::PAYLOAD_TOO_LARGE,
        HOME_ROWS_RESPONSE_TOO_LARGE,
    );
    let mut blocker = pool.begin().await?;
    sqlx::query("LOCK TABLE catalog_index_entries IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocker)
        .await?;
    let started = Instant::now();
    let timeout = send(&server, &auth, &counts).await;
    let elapsed = started.elapsed();
    error(timeout, StatusCode::SERVICE_UNAVAILABLE, HOME_ROWS_TIMEOUT);
    assert!(
        elapsed >= Duration::from_millis(4700)
            && elapsed < Duration::from_millis(6000),
        "one absolute5s: {elapsed:?}"
    );
    blocker.rollback().await?;
    let recovered = read(&server, &auth, &counts).await;
    assert_eq!(recovered.windows[0].total, Some(50));
    let corpus = state
        .unit_of_work()
        .content_access
        .resolve_corpus(owner)
        .await?;
    let narrow = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with((*pool.connect_options()).clone())
        .await?;
    let held = narrow.acquire().await?;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(150);
    let started = Instant::now();
    let result = home_rows::prepare(
        &narrow,
        &corpus,
        counts.clone(),
        WatchResumePolicy::from_env(),
        deadline,
    )
    .await;
    assert!(
        matches!(result,Err(ferrex_core::error::MediaError::Conflict(ref code)) if code==HOME_ROWS_TIMEOUT)
    );
    assert!(started.elapsed() < Duration::from_millis(500));
    drop(held);
    narrow.close().await;
    println!(
        "HOME_ROWS_BOUNDS_EVIDENCE {}",
        json!({"sql_error_savepoint_recovers_next_ready_window":true,"counts_only_skips_oversized_summaries":true,"escaped_json_256k_ceiling":true,"absolute_timeout_ms":elapsed.as_secs_f64()*1000.0,"pool_recovery_after_blocker_release":true,"acquisition_uses_original_deadline":true,"post_admission_instant_backend_cancellation_proven":false})
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_rows_fifty_thousand_counts_windows_and_set_based_continue_stay_bounded(
    pool: PgPool,
) -> Result<()> {
    let fixture_started = Instant::now();
    let (server, state, _temp, owner, auth) =
        app(&pool, "home_rows_50k").await?;
    let libs = Libraries::new();
    fixture::seed(&pool, libs, 45_000, 5_000, true).await?;
    permit(&state, owner, libs).await?;
    // Give the resume trigger accurate media_id selectivity before the
    // 90,000 writes. A fresh database may still have empty-table statistics.
    sqlx::query("ANALYZE media_files").execute(&pool).await?;
    sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) SELECT $1,lpad(to_hex(n),32,'0')::uuid,0,200,1000,500000,500000 FROM generate_series(1,45000) n").bind(owner).execute(&pool).await?;
    // Every Movie also has a legacy alias; dedup must precede total/window.
    sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) SELECT $1,lpad(to_hex(100000+n),32,'0')::uuid,0,200,1000,499000,499000 FROM generate_series(1,45000) n").bind(owner).execute(&pool).await?;
    sqlx::query("INSERT INTO user_episode_state(user_id,tmdb_series_id,season_number,episode_number,position,duration,last_watched,is_completed,last_media_uuid) SELECT $1,1000000+n,1,1,200,1000,500000,false,$2 FROM generate_series(1,5000) n").bind(owner).bind(id(900_000)).execute(&pool).await?;
    fixture::refresh(&pool).await?;
    let fixture_seconds = fixture_started.elapsed().as_secs_f64();
    assert!(
        fixture_seconds <= 220.0,
        "bounded Home fixture exceeded220s"
    );
    let logical:i64=sqlx::query_scalar("SELECT sum(octet_length(payload::text))::bigint FROM media_metadata_snapshots").fetch_one(&pool).await?;
    let physical: i64 =
        sqlx::query_scalar("SELECT pg_database_size(current_database())")
            .fetch_one(&pool)
            .await?;
    assert!(logical > 5_000_000_000 && physical < 2_000_000_000);
    sqlx::raw_sql("ANALYZE catalog_index_entries; ANALYZE catalog_index_ready; ANALYZE user_watch_progress; ANALYZE user_episode_state; ANALYZE episode_references; ANALYZE season_references; ANALYZE media_files; ANALYZE movie_references; ANALYZE series;").execute(&pool).await?;
    let windows = vec![
        window(HomeRowKey::RecentlyReleasedMovies, 0, 20),
        window(HomeRowKey::RecentlyReleasedSeries, 0, 10),
        window(HomeRowKey::ContinueWatching, 45_000, 10),
        library(libs.movies, HomeLibraryMediaKind::Movie, 5),
        library(libs.series, HomeLibraryMediaKind::Series, 5),
        window(HomeRowKey::RecentlyAddedMovies, 0, 0),
        window(HomeRowKey::RecentlyAddedSeries, 0, 0),
        library(libs.empty, HomeLibraryMediaKind::Movie, 0),
    ];
    let body = request(windows);
    let started = Instant::now();
    let result = read(&server, &auth, &body).await;
    let http_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert!(http_ms < 5500.0);
    assert_eq!(
        result
            .windows
            .iter()
            .map(|r| r.members.len())
            .sum::<usize>(),
        50
    );
    assert_eq!(
        result.windows.iter().map(|r| r.total).collect::<Vec<_>>(),
        vec![
            Some(50),
            Some(50),
            Some(50_000),
            Some(45_000),
            Some(5_000),
            Some(50),
            Some(50),
            Some(0)
        ]
    );
    let expected = (1..200)
        .filter(|n| n % 3 == 2 && n % 4 != 0)
        .take(20)
        .map(movie)
        .collect::<Vec<_>>();
    assert_eq!(ids(&result.windows[0]), expected);
    assert_eq!(
        ids(&result.windows[2]),
        (1..=10).map(series).collect::<Vec<_>>()
    );
    for (index, m) in result.windows[2].members.iter().enumerate() {
        let playback = m.playback.as_ref().unwrap();
        assert_eq!(
            playback.media_id,
            MediaID::Episode(EpisodeID(episode(index as u128 + 1, 1)))
        );
        assert_eq!(
            playback.parent_series_id,
            Some(SeriesID(id(index as u128 + 1)))
        );
    }
    let counts = request(vec![
        window(HomeRowKey::ContinueWatching, 0, 0),
        library(libs.movies, HomeLibraryMediaKind::Movie, 0),
    ]);
    let started = Instant::now();
    let count_result = read(&server, &auth, &counts).await;
    let counts_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(count_result.windows[0].total, Some(50_000));
    assert!(count_result.windows.iter().all(|r| r.members.is_empty()));
    let mut continue_window_ms = Vec::new();
    for (start, expected) in [
        (40u32, (41..=60).map(movie).collect::<Vec<_>>()),
        (50_000, Vec::new()),
        (60_000, Vec::new()),
    ] {
        let started = Instant::now();
        let windowed = read(
            &server,
            &auth,
            &request(vec![window(HomeRowKey::ContinueWatching, start, 20)]),
        )
        .await;
        continue_window_ms.push(json!({"start":start,"limit":20,"ms":started.elapsed().as_secs_f64() * 1000.0}));
        assert_eq!(windowed.windows[0].total, Some(50_000), "start {start}");
        assert_eq!(ids(&windowed.windows[0]), expected, "start {start}");
    }
    // The totals scan unfiltered All Browse used to run beside its entries.
    let totals_plan: Value = sqlx::query_scalar("EXPLAIN (ANALYZE,BUFFERS,FORMAT JSON) SELECT kind,count(*) AS total FROM catalog_index_entries e JOIN catalog_index_ready r ON r.library_id=e.library_id AND r.storage_generation=e.generation WHERE e.library_id=ANY($1) GROUP BY kind")
        .bind(vec![libs.movies, libs.series, libs.empty])
        .fetch_one(&pool)
        .await?;
    // Same parameterized production eligibility/order, with a bounded outer
    // projection. Capture plans before deciding whether Home needs an index.
    let recent_sql = "SELECT e.kind,e.media_id,e.library_id,NULL::uuid target_id,NULL::boolean resume,NULL::real position,NULL::real duration,NULL::bigint last_watched FROM catalog_index_entries e JOIN catalog_index_ready r ON r.library_id=e.library_id AND r.storage_generation=e.generation WHERE e.library_id=ANY($1) AND e.kind=$2 ORDER BY e.home_release_date DESC NULLS LAST,CASE e.kind WHEN 'movie' THEN 0 ELSE 1 END,e.media_id,e.library_id LIMIT $3 OFFSET $4";
    let recent: Value = sqlx::query_scalar(&format!(
        "EXPLAIN (ANALYZE,BUFFERS,FORMAT JSON) {recent_sql}"
    ))
    .bind(vec![libs.movies, libs.series, libs.empty])
    .bind("movie")
    .bind(20i64)
    .bind(0i64)
    .fetch_one(&pool)
    .await?;
    assert_eq!(recent[0]["Plan"]["Actual Rows"], 20);
    let continue_sql = include_str!(
        "../../ferrex-core/src/database/repositories/indices/home_continue.sql"
    );
    let policy = WatchResumePolicy::from_env();
    let continue_plan:Value=sqlx::query_scalar(&format!("EXPLAIN (ANALYZE,BUFFERS,FORMAT JSON) {continue_sql} SELECT kind,media_id,library_id,target_id,resume,position,duration,last_watched FROM continue_items ORDER BY last_watched DESC,CASE kind WHEN 'movie' THEN 0 ELSE 1 END,media_id,library_id LIMIT $7 OFFSET $8")).bind(owner).bind(vec![libs.movies,libs.series,libs.empty]).bind(policy.resume_min_position_seconds).bind(policy.resume_min_progress_ratio).bind(policy.resume_min_remaining_seconds).bind(policy.completion_threshold).bind(10i64).bind(45_000i64).fetch_one(&pool).await?;
    assert_eq!(continue_plan[0]["Plan"]["Actual Rows"], 10);
    // The separate count the executor used to run before every Continue page,
    // and the single windowed page that now reports the same total.
    let continue_count_plan:Value=sqlx::query_scalar(&format!("EXPLAIN (ANALYZE,BUFFERS,FORMAT JSON) {continue_sql} SELECT count(*) FROM continue_items")).bind(owner).bind(vec![libs.movies,libs.series,libs.empty]).bind(policy.resume_min_position_seconds).bind(policy.resume_min_progress_ratio).bind(policy.resume_min_remaining_seconds).bind(policy.completion_threshold).fetch_one(&pool).await?;
    let continue_counted_window_plan:Value=sqlx::query_scalar(&format!("EXPLAIN (ANALYZE,BUFFERS,FORMAT JSON) {continue_sql} SELECT kind,media_id,library_id,target_id,resume,position,duration,last_watched,count(*) OVER () AS total FROM continue_items ORDER BY last_watched DESC,CASE kind WHEN 'movie' THEN 0 ELSE 1 END,media_id,library_id LIMIT $7 OFFSET $8")).bind(owner).bind(vec![libs.movies,libs.series,libs.empty]).bind(policy.resume_min_position_seconds).bind(policy.resume_min_progress_ratio).bind(policy.resume_min_remaining_seconds).bind(policy.completion_threshold).bind(10i64).bind(45_000i64).fetch_one(&pool).await?;
    assert_eq!(continue_counted_window_plan[0]["Plan"]["Actual Rows"], 10);
    let continue_statement_ms = json!({
        "before_count_ms": continue_count_plan[0]["Execution Time"],
        "before_page_ms": continue_plan[0]["Execution Time"],
        "after_counted_page_ms": continue_counted_window_plan[0]["Execution Time"],
    });
    let evidence = json!({"source":"Home executor only; accepted warm publication gate not repeated","movie_rows":45000,"series_rows":5000,"continue_total_after_90000_movie_aliases_and_5000_series":50000,"logical_metadata_bytes":logical,"physical_database_bytes":physical,"fixture_seconds":fixture_seconds,"http_8_windows_50_members_ms":http_ms,"counts_only_ms":counts_ms,"continue_window_ms":continue_window_ms,"unfiltered_all_totals_plan":totals_plan,"serialized_bytes":serde_json::to_vec(&ferrex_core::api::ApiResponse::success(&result))?.len(),"recent_release_window_plan":recent,"set_based_continue_window_plan":continue_plan,"continue_statement_ms":continue_statement_ms,"continue_counted_window_plan":continue_counted_window_plan,"all_rust_membership_materialization":false,"per_series_client_queries":false,"new_home_index_added":false,"native_acceptance":false});
    if let Ok(path) = std::env::var("FERREX_HOME_ROWS_EVIDENCE") {
        std::fs::write(path, serde_json::to_vec_pretty(&evidence)?)?;
    }
    println!("HOME_ROWS_50K_EVIDENCE {}", evidence);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_global_watch_filters_switch_only_after_setup_and_keep_continue(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _temp, owner, auth) =
        app(&pool, "home_global_projection").await?;
    let libs = Libraries::new();
    fixture::seed(&pool, libs, 3, 1, false).await?;
    permit(&state, owner, libs).await?;
    // Existing accounts wait for deliberate setup; newly created accounts use
    // schema051's true default without operator work.
    assert!(sqlx::query_scalar::<_,bool>("SELECT global_watch_ready FROM catalog_index_watch_sequence WHERE account_id=$1").bind(owner).fetch_one(&pool).await?);
    sqlx::query("UPDATE catalog_index_watch_sequence SET global_watch_ready=false WHERE account_id=$1").bind(owner).execute(&pool).await?;
    fixture::movie_progress(&pool, owner, id(1), 400.0, 1000.0, 100, 0).await?;
    fixture::refresh(&pool).await?;
    let mut completed = library(libs.movies, HomeLibraryMediaKind::Movie, 5);
    completed.query = Some(query(SortBy::Title, SortOrder::Ascending));
    completed.query.as_mut().unwrap().filters.watch_status =
        Some(WatchStatusFilter::Completed);
    let before = read(
        &server,
        &auth,
        &request(vec![
            completed.clone(),
            window(HomeRowKey::ContinueWatching, 0, 5),
        ]),
    )
    .await;
    assert_eq!(before.windows[0].total, Some(0));
    assert_eq!(before.windows[1].members.len(), 1);
    let continue_before = serde_json::to_value(&before.windows[1].members)?;
    sqlx::query("INSERT INTO user_global_watch_state(owner_id,canonical_media_key,is_watched,completion_count,last_completed_at) VALUES($1,'v1:tmdb:movie:1',true,3,$2),($1,'v1:tmdb:movie:900000',true,5,$2)").bind(owner).bind(chrono::Utc::now().timestamp_millis()).execute(&pool).await?;
    assert_eq!(
        read(&server, &auth, &request(vec![completed.clone()]))
            .await
            .windows[0]
            .total,
        Some(0)
    );
    sqlx::query("UPDATE catalog_index_watch_sequence SET global_watch_ready=true,sequence=sequence+1 WHERE account_id=$1").bind(owner).execute(&pool).await?;
    let after = read(
        &server,
        &auth,
        &request(vec![
            completed.clone(),
            window(HomeRowKey::ContinueWatching, 0, 5),
        ]),
    )
    .await;
    assert_eq!(after.windows[0].total, Some(1));
    assert_eq!(after.windows[0].members[0].media_id, movie(1));
    assert_eq!(
        serde_json::to_value(&after.windows[1].members)?,
        continue_before
    );
    assert!(after.stamp.watch_sequence > before.stamp.watch_sequence);
    for (filter, count) in [
        (WatchStatusFilter::InProgress, 1),
        (WatchStatusFilter::RecentlyWatched { days: 1 }, 1),
        (WatchStatusFilter::Unwatched, 2),
    ] {
        completed.query.as_mut().unwrap().filters.watch_status = Some(filter);
        assert_eq!(
            read(&server, &auth, &request(vec![completed.clone()]))
                .await
                .windows[0]
                .total,
            Some(count)
        );
    }
    assert_eq!(sqlx::query_scalar::<_,f32>("SELECT position FROM user_watch_progress WHERE user_id=$1 AND media_uuid=$2").bind(owner).bind(id(1)).fetch_one(&pool).await?,400.0);
    Ok(())
}
