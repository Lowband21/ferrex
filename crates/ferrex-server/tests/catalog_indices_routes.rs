//! Production-router proof for persisted scalar Browse, Save parity and hydration.
use anyhow::Result;
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use ferrex_core::api::{
    routes::v1,
    types::{catalog_indices::*, collection_authoring::*, media_references::*},
};
use ferrex_model::{EpisodeID, MediaID, MovieID, SeasonID, SeriesID};
use ferrex_server::infra::startup::NoopStartupHooks;
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use std::{net::SocketAddr, time::Instant};
use uuid::Uuid;
#[path = "fixtures/catalog.rs"]
mod catalog_fixture;
mod common;
use catalog_fixture::seed;
fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}
fn request() -> Value {
    json!({"schema_version":1,"request_id":Uuid::now_v7(),"filters":{"genres":[],"sort":"title","order":"ascending"},"expected":null})
}
async fn browse(
    pool: &PgPool,
    server: &TestServer,
    auth: &str,
    request: &Value,
) -> AllLibraryIndicesResponse {
    catalog_fixture::refresh(pool).await.unwrap();
    let response = server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", auth)
        .json(request)
        .await;
    response.assert_status_ok();
    let value: Value = response.json();
    serde_json::from_value(value["data"].clone()).unwrap()
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn indexed_catalog_scale_authority_refresh_save_and_bounded_hydration(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "catalog_owner").await?;
    let (other, other_token) =
        common::create_test_account(&server, &state, "catalog_other").await?;
    let auth = format!("Bearer {token}");
    let other_auth = format!("Bearer {other_token}");
    let movies = Uuid::now_v7();
    let series = Uuid::now_v7();
    let hidden = Uuid::now_v7();
    let started = Instant::now();
    seed(&pool, movies, series, hidden).await?;
    let seed_ms = started.elapsed().as_secs_f64() * 1000.0;
    let logical_bytes: i64=sqlx::query_scalar("SELECT sum(octet_length(payload::text))::bigint FROM media_metadata_snapshots").fetch_one(&pool).await?;
    for account in [owner, other] {
        state.unit_of_work().content_access.update_policy(account,owner,ferrex_core::api::types::content_access::UpdateContentAccessRequest {expected_revision:1,all_libraries:false,library_ids:vec![ferrex_model::LibraryId(movies),ferrex_model::LibraryId(series)]}).await?;
    }
    server
        .get(v1::libraries::INDEX_CAPABILITIES)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    server
        .post(v1::libraries::ALL_INDICES)
        .json(&request())
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    server
        .post(v1::media::RESOLVE_REFERENCES)
        .json(&json!({}))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let cap = server
        .get(v1::libraries::INDEX_CAPABILITIES)
        .add_header("authorization", &auth)
        .await;
    cap.assert_status_ok();
    let cap: Value = cap.json();
    let cap: CatalogIndicesCapabilities =
        serde_json::from_value(cap["data"].clone())?;
    assert!(cap.all_libraries_v1);
    let started = Instant::now();
    let initial = browse(&pool, &server, &auth, &request()).await;
    let cold_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert!(initial.complete);
    assert!(initial.sort_values.is_empty());
    assert_eq!(initial.items.len(), 3210);
    // Only "Catalogue …" is visible, never the hidden title's initial.
    assert_eq!(
        initial.valid_sort_groups(),
        &[CatalogSortGroup {
            start: 0,
            label: "C".into()
        }]
    );
    assert_eq!(initial.movies.len(), 2796);
    assert_eq!(initial.series.len(), 414);
    assert_eq!(initial.counts.movies.total, 2796);
    assert_eq!(initial.counts.series.total, 414);
    assert_eq!(initial.counts.movies.matched, 2796);
    assert_eq!(initial.counts.series.matched, 414);
    assert_eq!(initial.items[0].media_id, MediaID::Movie(MovieID(id(1))));
    assert_eq!(
        initial.items[2796].media_id,
        MediaID::Series(SeriesID(id(1)))
    );
    assert!(!initial.items.iter().any(|v| v.library_id.0 == hidden));
    assert_eq!(initial.movies, (0..2796).collect::<Vec<_>>());
    assert_eq!(initial.series, (2796..3210).collect::<Vec<_>>());
    let mut warm_ms = vec![];
    for _ in 0..20 {
        let started = Instant::now();
        let warm = browse(&pool, &server, &auth, &request()).await;
        warm_ms.push(started.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(warm.items, initial.items);
        assert_eq!(warm.stamp, initial.stamp);
    }
    assert!(serde_json::to_vec(&initial)?.len() < 1_000_000);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM catalog_index_dirty WHERE library_id=ANY($1)"
        )
        .bind(vec![movies, series])
        .fetch_one(&pool)
        .await?,
        0
    );
    // Every advertised sort and both directions execute through Browse and the
    // existing collection preview seam with the same ordered membership hash.
    for sort in &cap.supported_sorts {
        for order in ["ascending", "descending"] {
            let mut q = request();
            q["filters"]["sort"] = serde_json::to_value(sort)?;
            q["filters"]["order"] = json!(order);
            let result = browse(&pool, &server, &auth, &q).await;
            assert_eq!(result.items.len(), 3210);
            let runs = result.valid_sort_groups();
            assert!(!runs.is_empty(), "{sort:?} {order}");
            let ascending = order == "ascending";
            use ferrex_core::query::types::SortBy;
            // Locate the same movie in both directions and in the combined
            // order. The display value must come from its own row, even if
            // the UUID also belongs to a series.
            if *sort != SortBy::Title {
                let position = result
                    .items
                    .iter()
                    .position(|item| {
                        item.media_id == MediaID::Movie(MovieID(id(1)))
                    })
                    .unwrap();
                assert_eq!(
                    result.valid_sort_values().len(),
                    result.items.len()
                );
                assert_eq!(
                    result.sort_values[position],
                    match sort {
                        SortBy::DateAdded => Some(18_263),
                        SortBy::CreatedAt => Some(18_629),
                        SortBy::ReleaseDate => Some(11_323),
                        SortBy::LastWatched => None,
                        SortBy::Runtime => Some(1),
                        SortBy::Rating | SortBy::Popularity => Some(1_000),
                        SortBy::Bitrate => Some(1_001),
                        SortBy::FileSize => Some(10_001),
                        SortBy::ContentRating => Some(6),
                        SortBy::Resolution => Some(1080),
                        _ => panic!("unexpected sort {sort:?}"),
                    },
                    "{sort:?} {order}"
                );
            }
            match sort {
                SortBy::ContentRating | SortBy::Resolution => {
                    let labels = match sort {
                        SortBy::ContentRating => ["PG", "R"],
                        _ => ["1080p+", "2160p+"],
                    };
                    assert_eq!(runs.len(), 2);
                    assert_eq!(runs[0].label, labels[usize::from(!ascending)]);
                    assert_eq!(runs[1].start, 1605);
                    assert_eq!(runs[1].label, labels[usize::from(ascending)]);
                }
                SortBy::LastWatched => assert_eq!(runs[0].label, "Never"),
                SortBy::ReleaseDate => {
                    assert_eq!(runs.len(), 20);
                    assert_eq!(
                        runs[0].label,
                        if ascending { "2000" } else { "2019" }
                    );
                }
                SortBy::Runtime => {
                    let series = runs.last().unwrap();
                    assert_eq!(result.sort_values[series.start as usize], None);
                    assert_eq!(
                        (series.start, series.label.as_str()),
                        (2796, "Unknown")
                    );
                }
                _ => {}
            }
            let input =
                json!({"kind":"expression","query":result.normalized_query});
            let p = server
                .post(v1::collections::BROWSE_PREVIEW)
                .add_header("authorization", &auth)
                .json(&json!({"schema_version":1,"input":input}))
                .await;
            p.assert_status_ok();
            let p: Value = p.json();
            let p: BrowseCollectionPreview =
                serde_json::from_value(p["data"].clone())?;
            assert_eq!(
                p.observation.ordered_membership_hash,
                result.observation.unwrap().ordered_membership_hash
            );
            let first = match (sort, order) {
                (
                    SortBy::Title
                    | SortBy::Popularity
                    | SortBy::FileSize
                    | SortBy::DateAdded
                    | SortBy::CreatedAt,
                    "ascending",
                ) => MediaID::Movie(MovieID(id(1))),
                (
                    SortBy::Title
                    | SortBy::Popularity
                    | SortBy::FileSize
                    | SortBy::DateAdded
                    | SortBy::CreatedAt,
                    _,
                ) => MediaID::Series(SeriesID(id(3210))),
                (SortBy::Runtime | SortBy::Bitrate, "ascending") => {
                    MediaID::Movie(MovieID(id(1)))
                }
                (SortBy::Runtime | SortBy::Bitrate, _) => {
                    MediaID::Movie(MovieID(id(2796)))
                }
                (SortBy::Rating, "ascending") => {
                    MediaID::Movie(MovieID(id(10)))
                }
                (SortBy::Rating, _) => MediaID::Movie(MovieID(id(9))),
                (SortBy::ContentRating | SortBy::Resolution, "ascending") => {
                    MediaID::Movie(MovieID(id(1)))
                }
                (SortBy::ContentRating | SortBy::Resolution, _) => {
                    MediaID::Movie(MovieID(id(2)))
                }
                (SortBy::ReleaseDate, "ascending") => {
                    MediaID::Movie(MovieID(id(20)))
                }
                (SortBy::ReleaseDate, _) => MediaID::Movie(MovieID(id(19))),
                (SortBy::LastWatched, _) => MediaID::Movie(MovieID(id(1))),
                _ => unreachable!(),
            };
            assert_eq!(result.items[0].media_id, first, "{sort:?} {order}");
        }
    }
    let filters = [
        json!({"media_type":"movie"}),
        json!({"media_type":"series"}),
        json!({"genres":["Action"]}),
        json!({"content_ratings":[]}),
        json!({"content_ratings":[" pg ", "PG"]}),
        json!({"content_ratings":["R", "PG"]}),
        json!({"content_ratings":["PG"], "genres":["Drama"]}),
        json!({"content_ratings":["R"], "media_type":"series"}),
        json!({"year_range":{"min":2001,"max":2001}}),
        json!({"rating_range":{"min":80,"max":90}}),
        json!({"resolution_range":{"min":2160,"max":2160}}),
        json!({"search":"space voyage"}),
        json!({"search":"%"}),
    ];
    let expected = [
        2796, 414, 1605, 3210, 1605, 3210, 0, 207, 161, 642, 1605, 3210, 0,
    ];
    for (filter, expected) in filters.into_iter().zip(expected) {
        let mut q = request();
        for (key, value) in filter.as_object().unwrap() {
            q["filters"][key] = value.clone();
        }
        let r = browse(&pool, &server, &auth, &q).await;
        assert_eq!(r.items.len(), expected, "{filter}");
        // Partition totals stay scope totals for every filtered shape.
        assert_eq!(r.counts.movies.total, 2796, "{filter}");
        assert_eq!(r.counts.series.total, 414, "{filter}");
        assert_eq!(r.counts.movies.matched, r.movies.len(), "{filter}");
        assert_eq!(r.counts.series.matched, r.series.len(), "{filter}");
        match filter["media_type"].as_str() {
            Some("movie") => assert_eq!(r.counts.series.matched, 0),
            Some("series") => assert_eq!(r.counts.movies.matched, 0),
            _ => {}
        }
    }
    // These two raw writes model a legacy account before migration to
    // global completion state. The persisted watch times are milliseconds.
    sqlx::query("UPDATE catalog_index_watch_sequence SET global_watch_ready=false WHERE account_id=$1")
        .bind(owner).execute(&pool).await?;
    // Movie/Series UUID collision must not share watch state; Series completion
    // derives only from its typed Episode children or typed Series completion.
    sqlx::query("INSERT INTO user_completed_media(user_id,media_uuid,media_type,completed_at) VALUES($1,$2,0,(extract(epoch FROM now())*1000)::bigint)").bind(owner).bind(id(1)).execute(&pool).await?;
    let mut watched = request();
    watched["filters"]["watch_status"] = json!("Completed");
    // WatchStatusFilter uses its established serde spelling.
    watched["filters"]["watch_status"] = serde_json::to_value(
        ferrex_core::domain::watch::WatchStatusFilter::Completed,
    )?;
    let done = browse(&pool, &server, &auth, &watched).await;
    assert_eq!(done.items.len(), 1);
    assert_eq!(done.items[0].media_id, MediaID::Movie(MovieID(id(1))));
    assert!(done.stamp.watch_sequence > initial.stamp.watch_sequence);
    assert_eq!(done.stamp.catalog_sequence, initial.stamp.catalog_sequence);
    let foreign = browse(&pool, &server, &other_auth, &watched).await;
    assert!(foreign.items.is_empty());
    assert_eq!(foreign.stamp.watch_sequence, 0);
    sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,3,10,100,(extract(epoch FROM now())*1000)::bigint,1)").bind(owner).bind(id(32797)).execute(&pool).await?;
    watched["filters"]["watch_status"] = serde_json::to_value(
        ferrex_core::domain::watch::WatchStatusFilter::InProgress,
    )?;
    let progress = browse(&pool, &server, &auth, &watched).await;
    assert_eq!(progress.items.len(), 1);
    assert_eq!(progress.items[0].media_id, MediaID::Series(SeriesID(id(1))));
    watched["filters"]["watch_status"] = serde_json::to_value(
        ferrex_core::domain::watch::WatchStatusFilter::RecentlyWatched {
            days: 7,
        },
    )?;
    assert_eq!(browse(&pool, &server, &auth, &watched).await.items.len(), 2);
    // The opt-in viewport and the ordinary index must also agree for an
    // account using global state. Switch the completion to a different movie
    // so an accidental legacy read cannot produce a passing result.
    // The last millisecond of 2023 must stay on its UTC calendar day.
    sqlx::query("INSERT INTO user_global_watch_state(owner_id,canonical_media_key,is_watched,completion_count,last_completed_at) VALUES($1,'v1:tmdb:movie:2',true,1,$2)")
        .bind(owner).bind(1_704_067_199_999_i64).execute(&pool).await?;
    sqlx::query("UPDATE catalog_index_watch_sequence SET global_watch_ready=true,sequence=sequence+1 WHERE account_id=$1")
        .bind(owner).execute(&pool).await?;
    watched["filters"]["watch_status"] = serde_json::to_value(
        ferrex_core::domain::watch::WatchStatusFilter::Completed,
    )?;
    watched["filters"]["sort"] = json!("last_watched");
    let global = browse(&pool, &server, &auth, &watched).await;
    assert_eq!(global.items.len(), 1);
    assert_eq!(global.items[0].media_id, MediaID::Movie(MovieID(id(2))));
    assert_eq!(global.sort_values, [Some(19_722)]);
    let combined = server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", &auth)
        .add_header(FIRST_CARDS_V1, "10")
        .json(&watched)
        .await;
    combined.assert_status_ok();
    let page: BrowsePageV1 =
        serde_json::from_value(combined.json::<Value>()["data"].clone())?;
    assert_eq!(page.index.items, global.items);
    assert_eq!(page.index.sort_values, global.sort_values);
    assert_eq!(page.first_cards.stamp, global.stamp);
    assert_eq!(page.first_cards.items.len(), 1);
    assert_eq!(page.first_cards.items[0].media_id, global.items[0].media_id);
    // Actual Save uses the returned installed query and original observation.
    let saved = browse(&pool, &server, &auth, &request()).await;
    assert!(
        saved
            .items
            .iter()
            .any(|v| v.media_id == MediaID::Movie(MovieID(id(2))))
    );
    let input = json!({"kind":"expression","query":saved.normalized_query});
    let save = json!({"schema_version":1,"operation_id":Uuid::now_v7(),"title":"All indexed","input":input,"expected_observation":saved.observation});
    let receipt = server
        .post(v1::collections::BROWSE_CREATE)
        .add_header("authorization", &auth)
        .json(&save)
        .await;
    receipt.assert_status_ok();
    let receipt: Value = receipt.json();
    let receipt: CollectionAuthoringReceipt =
        serde_json::from_value(receipt["data"].clone())?;
    assert_eq!(receipt.result_revision, 1);
    let stored:Value=sqlx::query_scalar("SELECT query_json FROM collection_browse_queries WHERE collection_id=$1").bind(receipt.collection_id.0).fetch_one(&pool).await?;
    assert_eq!(
        stored,
        saved
            .normalized_query
            .map(|v| serde_json::to_value(v).unwrap())
            .unwrap()
    );
    let large=server.post(v1::media::RESOLVE_REFERENCES).add_header("authorization",&auth).json(&json!({"schema_version":1,"request_id":Uuid::now_v7(),"media_ids":(1..=50).map(|n|MediaID::Movie(MovieID(id(n)))).collect::<Vec<_>>(),"expected":null})).await;
    large.assert_status_ok();
    let large: Value = large.json();
    let hydration_50_bytes = serde_json::to_vec(&large)?.len();
    assert!(hydration_50_bytes > 1024 * 1024);
    assert!(hydration_50_bytes < 32 * 1024 * 1024);
    // Reuse the existing reference loader, with actual owners and no batch id.
    let ids = vec![
        MediaID::Movie(MovieID(id(1))),
        MediaID::Series(SeriesID(id(1))),
        MediaID::Season(SeasonID(id(22797))),
        MediaID::Episode(EpisodeID(id(32797))),
        MediaID::Movie(MovieID(id(99998))),
        MediaID::Movie(MovieID(id(88888))),
    ];
    let hydrate = json!({"schema_version":1,"request_id":Uuid::now_v7(),"media_ids":ids,"expected":null});
    let h = server
        .post(v1::media::RESOLVE_REFERENCES)
        .add_header("authorization", &auth)
        .json(&hydrate)
        .await;
    h.assert_status_ok();
    let h: Value = h.json();
    let h: ResolveMediaReferencesResponse =
        serde_json::from_value(h["data"].clone())?;
    assert_eq!(
        h.request_id,
        hydrate["request_id"].as_str().unwrap().parse::<Uuid>()?
    );
    assert_eq!(h.items.len(), 6);
    assert_eq!(h.authority.account_id, owner);
    for (item, expected) in h.items.iter().zip(&ids) {
        assert_eq!(&item.media_id, expected);
    }
    for item in &h.items[..4] {
        assert!(item.reference.is_some(), "missing {:?}", item.media_id);
        assert!(item.library_id.is_some());
    }
    for item in &h.items[4..] {
        assert!(item.reference.is_none());
        assert!(item.library_id.is_none());
    }
    if let Ok(directory) = std::env::var("FERREX_CATALOG_FIXTURE_EXPORT") {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::path::Path::new(&directory);
        std::fs::create_dir_all(directory)?;
        std::fs::set_permissions(
            directory,
            std::fs::Permissions::from_mode(0o700),
        )?;
        let database: String = sqlx::query_scalar("SELECT current_database()")
            .fetch_one(&pool)
            .await?;
        let dump = std::process::Command::new(std::env::var(
            "FERREX_CATALOG_PG_DUMP",
        )?)
        .args([
            "--host",
            &std::env::var("FERREX_CATALOG_PG_SOCKET")?,
            "--username",
            &std::env::var("FERREX_CATALOG_PG_USER")?,
            "--format=custom",
            "--file",
        ])
        .arg(directory.join("baseline.dump"))
        .arg(&database)
        .output()?;
        anyhow::ensure!(
            dump.status.success(),
            "fixture dump failed: {}",
            String::from_utf8_lossy(&dump.stderr)
        );
        let credentials = directory.join("credentials.json");
        std::fs::write(
            &credentials,
            serde_json::to_vec_pretty(
                &json!({"username":"catalog_owner","password":"Password#123","account_id":owner}),
            )?,
        )?;
        std::fs::set_permissions(
            credentials,
            std::fs::Permissions::from_mode(0o600),
        )?;
        std::fs::write(
            directory.join("identities.json"),
            serde_json::to_vec_pretty(
                &json!({"account_id":owner,"other_account_id":other,"movies_library_id":movies,"series_library_id":series,"denied_library_id":hidden,"browse_collection_id":receipt.collection_id,"available_movie_without_batch":ids[0],"native_movie_id":MediaID::Movie(MovieID(id(2))),"native_movie_is_saved_collection_member":saved.items.iter().any(|v|v.media_id==MediaID::Movie(MovieID(id(2)))),"available_series_same_uuid":ids[1],"available_season":ids[2],"available_episode":ids[3],"denied_movie":ids[4],"missing_movie":ids[5],"records":3210,"movies":2796,"series":414,"policy_revision":2}),
            )?,
        )?;
    }
    // File tombstones and episode facts invalidate only their owning libraries.
    let before = browse(&pool, &server, &auth, &request()).await;
    sqlx::query("UPDATE media_files SET tombstoned_at=now() WHERE id=ANY($1)")
        .bind(vec![id(10002), id(12797)])
        .execute(&pool)
        .await?;
    let started = Instant::now();
    let refreshed = browse(&pool, &server, &auth, &request()).await;
    let refresh_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(refreshed.items.len(), 3208);
    assert!(refreshed.stamp.catalog_sequence > before.stamp.catalog_sequence);
    let mut stale = request();
    stale["expected"] = serde_json::to_value(before.stamp)?;
    server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", &auth)
        .json(&stale)
        .await
        .assert_status(StatusCode::CONFLICT);
    let mut stale_save = save.clone();
    stale_save["operation_id"] = json!(Uuid::now_v7());
    server
        .post(v1::collections::BROWSE_CREATE)
        .add_header("authorization", &auth)
        .json(&stale_save)
        .await
        .assert_status(StatusCode::CONFLICT);
    let mut unavailable = hydrate.clone();
    unavailable["media_ids"] = json!([MediaID::Series(SeriesID(id(1)))]);
    let r = server
        .post(v1::media::RESOLVE_REFERENCES)
        .add_header("authorization", &auth)
        .json(&unavailable)
        .await;
    r.assert_status_ok();
    let r: Value = r.json();
    assert!(r["data"]["items"][0]["reference"].is_null());
    // Empty writes do not invent a catalog generation.
    sqlx::query("UPDATE movie_references SET title=title WHERE false")
        .execute(&pool)
        .await?;
    assert_eq!(
        browse(&pool, &server, &auth, &request())
            .await
            .stamp
            .catalog_sequence,
        refreshed.stamp.catalog_sequence
    );
    // Reference move, snapshot mutation, and deletion refresh the owning scope.
    sqlx::query("UPDATE movie_references SET title='A changed' WHERE id=$1")
        .bind(id(3))
        .execute(&pool)
        .await?;
    assert_eq!(
        browse(&pool, &server, &auth, &request()).await.items[0].media_id,
        MediaID::Movie(MovieID(id(3)))
    );
    sqlx::query("UPDATE media_metadata_snapshots SET payload=jsonb_set(payload,'{genres}','[{\"name\":\"Unique\"}]') WHERE media_kind='movie' AND media_id=$1").bind(id(4)).execute(&pool).await?;
    let mut unique = request();
    unique["filters"]["genres"] = json!(["Unique"]);
    assert_eq!(browse(&pool, &server, &auth, &unique).await.items.len(), 1);
    sqlx::query("DELETE FROM movie_references WHERE id=$1")
        .bind(id(4))
        .execute(&pool)
        .await?;
    assert!(
        browse(&pool, &server, &auth, &unique)
            .await
            .items
            .is_empty()
    );
    // Inclusive tenths must retain the normalized REAL boundary exactly;
    // an explicit missing snapshot value must not resurrect older SQL metadata.
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'poster','/fixture/movie.jpg',$2,'movie',100,150,0,0)").bind(id(75000)).bind(id(5)).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,vote_average,primary_poster_image_id) VALUES($1,$2,1,5,'Boundary',8.9,$3)").bind(id(5)).bind(movies).bind(id(75000)).execute(&pool).await?;
    sqlx::query("DELETE FROM media_metadata_snapshots WHERE media_kind='movie' AND media_id=$1").bind(id(5)).execute(&pool).await?;
    let mut boundary = request();
    boundary["filters"]["rating_range"] = json!({"min":89,"max":89});
    let exact = browse(&pool, &server, &auth, &boundary).await;
    assert_eq!(exact.items.len(), 1);
    assert_eq!(exact.items[0].media_id, MediaID::Movie(MovieID(id(5))));
    sqlx::query(r#"INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('movie',$1,5,'{"vote_average":null}',now())"#).bind(id(5)).execute(&pool).await?;
    assert!(
        browse(&pool, &server, &auth, &boundary)
            .await
            .items
            .is_empty()
    );
    check_title_initials(&pool, &server, &auth).await?;
    // Unsupported/bad shapes fail explicitly and never appear complete.
    for bad in [
        json!({"sort":"watch_progress"}),
        json!({"content_ratings":[""]}),
        json!({"media_type":"episode"}),
        json!({"rating_range":{"min":101,"max":102}}),
    ] {
        let mut q = request();
        for (k, v) in bad.as_object().unwrap() {
            q["filters"][k] = v.clone();
        }
        server
            .post(v1::libraries::ALL_INDICES)
            .add_header("authorization", &auth)
            .json(&q)
            .await
            .assert_status(StatusCode::BAD_REQUEST);
    }
    for bad in [
        json!({"request_id":Uuid::nil()}),
        json!({"media_ids":[]}),
        json!({"media_ids":[ids[0],ids[0]]}),
        json!({"media_ids":(1..=51).map(|n|MediaID::Movie(MovieID(id(n)))).collect::<Vec<_>>()}),
    ] {
        let mut q = hydrate.clone();
        for (k, v) in bad.as_object().unwrap() {
            q[k] = v.clone();
        }
        server
            .post(v1::media::RESOLVE_REFERENCES)
            .add_header("authorization", &auth)
            .json(&q)
            .await
            .assert_status(StatusCode::BAD_REQUEST);
    }
    // Deterministic late authority race: block the index read after middleware
    // captured its grant, revoke while blocked, then release the catalog lock.
    let mut blocker = pool.begin().await?;
    sqlx::query("LOCK TABLE catalog_index_state IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocker)
        .await?;
    let late_request = request();
    let late = server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", &auth)
        .json(&late_request);
    let revoke = async {
        let mut waiting = false;
        for _ in 0..200 {
            waiting=sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE '%catalog_index_prepare%')").fetch_one(&pool).await?;
            if waiting {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        anyhow::ensure!(
            waiting,
            "index query did not reach the authority race barrier"
        );
        state.unit_of_work().content_access.update_policy(owner,owner,ferrex_core::api::types::content_access::UpdateContentAccessRequest {expected_revision:2,all_libraries:false,library_ids:vec![]}).await?;
        Ok::<_, anyhow::Error>(())
    };
    let release = async {
        tokio::time::timeout(std::time::Duration::from_secs(2),async {
            loop {
                let waiting:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE 'SELECT revision FROM account_content_policies%')").fetch_one(&pool).await?;
                if waiting {break Ok::<_,anyhow::Error>(())}
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }).await??;
        blocker.commit().await?;
        Ok::<_, anyhow::Error>(())
    };
    let (late, revoke, release) = tokio::join!(late, revoke, release);
    revoke?;
    release?;
    late.assert_status_ok();
    let mut stale = hydrate.clone();
    stale["expected"] = serde_json::to_value(h.authority)?;
    server
        .post(v1::media::RESOLVE_REFERENCES)
        .add_header("authorization", &auth)
        .json(&stale)
        .await
        .assert_status(StatusCode::CONFLICT);
    let empty = browse(&pool, &server, &auth, &request()).await;
    assert!(empty.complete);
    assert!(empty.items.is_empty());
    assert!(empty.normalized_query.is_none());
    assert!(empty.observation.is_none());
    // Relation locks remain observable even when pg_stat_activity truncates
    // the long resolver SQL before its final alias.
    // Hydration's final authority fence rejects a grant revoked after
    // middleware captured it and before the loader returns.
    let mut blocker = pool.begin().await?;
    sqlx::query("LOCK TABLE media_files IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocker)
        .await?;
    let late=server.post(v1::media::RESOLVE_REFERENCES).add_header("authorization",&other_auth).json(&json!({"schema_version":1,"request_id":Uuid::now_v7(),"media_ids":[ids[0]],"expected":null}));
    let revoke = async {
        let mut blocked_query = None;
        for _ in 0..200 {
            blocked_query=sqlx::query_scalar::<_,String>("SELECT a.query FROM pg_locks l JOIN pg_stat_activity a ON a.pid=l.pid WHERE a.datname=current_database() AND l.relation='media_files'::regclass AND NOT l.granted LIMIT 1").fetch_optional(&pool).await?;
            if blocked_query.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let blocked_query = blocked_query.ok_or_else(|| {
            anyhow::anyhow!("hydration did not reach authority race barrier")
        })?;
        state.unit_of_work().content_access.update_policy(other,owner,ferrex_core::api::types::content_access::UpdateContentAccessRequest {expected_revision:2,all_libraries:false,library_ids:vec![]}).await?;
        blocker.commit().await?;
        Ok::<_, anyhow::Error>(blocked_query)
    };
    let (late, revoke) = tokio::join!(late, revoke);
    let hydration_barrier_query = revoke?;
    late.assert_status(StatusCode::CONFLICT);

    sqlx::query("ANALYZE catalog_index_entries")
        .execute(&pool)
        .await?;
    let explain = format!(
        "EXPLAIN (ANALYZE,BUFFERS,FORMAT JSON) {}",
        include_str!(
            "../../ferrex-core/src/database/repositories/indices/catalog.sql"
        )
    );
    let plan = sqlx::query(&explain)
        .bind(vec![movies, series])
        .bind(owner)
        .bind(None::<String>)
        .bind(Vec::<String>::new())
        .bind(None::<i32>)
        .bind(None::<i32>)
        .bind(None::<f64>)
        .bind(None::<f32>)
        .bind(None::<i32>)
        .bind(None::<i32>)
        .bind(None::<String>)
        .bind(None::<i64>)
        .bind(None::<String>)
        .bind(false)
        .bind(false)
        .bind("e.title_key")
        .bind(None::<String>)
        .bind(false)
        .bind(false)
        .bind(Vec::<String>::new())
        .bind(ferrex_core::api::types::filters::PARENTAL_RATINGS)
        .fetch_one(&pool)
        .await?
        .get::<Value, _>(0);
    warm_ms.sort_by(f64::total_cmp);
    let evidence = json!({"fixture_records":3210,"logical_metadata_bytes":logical_bytes,"seed_ms":seed_ms,"initial_with_explicit_background_refresh_ms":cold_ms,"warm_http_20_median_ms":warm_ms[10],"warm_http_20_p95_ms":warm_ms[18],"background_refresh_plus_http_two_libraries_ms":refresh_ms,"warm_plan":plan,"hydration_50_response_bytes":hydration_50_bytes,"hydration_revocation_barrier_query":hydration_barrier_query});
    println!("CATALOG_INDEX_EVIDENCE {}", evidence);
    if let Ok(path) = std::env::var("FERREX_CATALOG_EVIDENCE") {
        std::fs::write(path, serde_json::to_vec_pretty(&evidence)?)?;
    }
    // Inject derived rows solely to exercise the production 100001-match
    // refusal without a second full-metadata fixture. No truncated success.
    state.unit_of_work().content_access.update_policy(owner,owner,ferrex_core::api::types::content_access::UpdateContentAccessRequest {expected_revision:3,all_libraries:false,library_ids:vec![ferrex_model::LibraryId(movies)]}).await?;
    sqlx::query("INSERT INTO catalog_index_entries(kind,media_id,library_id,title,title_key,genres,watch_ids,generation) SELECT 'movie',lpad(to_hex(n),32,'0')::uuid,$1,'Bound '||n,'bound '||n,'{}'::text[],ARRAY[lpad(to_hex(n),32,'0')::uuid],r.storage_generation FROM generate_series(1000000,1100000) n CROSS JOIN catalog_index_ready r WHERE r.library_id=$1").bind(movies).execute(&pool).await?;
    server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", &auth)
        .json(&request())
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    Ok(())
}

// The filter deliberately matches the article itself, as well as words that
// contain "the". Only the ordering and its cursor should skip a whole article.
async fn check_title_initials(
    pool: &PgPool,
    server: &TestServer,
    auth: &str,
) -> Result<()> {
    for (n, title) in [
        (30, "The Fall"),
        (31, "Another Round"),
        (32, "THE\t  Arrival"),
        (33, "Theater Camp"),
        (34, "Fatherhood"),
        (35, "The"),
        (36, "The 39 Steps"),
        (37, "The Lighthouse"),
    ] {
        sqlx::query("UPDATE movie_references SET title=$1 WHERE id=$2")
            .bind(title)
            .bind(id(n))
            .execute(pool)
            .await?;
    }
    sqlx::query("UPDATE series SET title='The Last of Us' WHERE id=$1")
        .bind(id(2801))
        .execute(pool)
        .await?;

    let movie = |n| MediaID::Movie(MovieID(id(n)));
    let mut expected = [
        movie(36),
        movie(31),
        movie(32),
        movie(30),
        movie(34),
        MediaID::Series(SeriesID(id(2801))),
        movie(37),
        movie(35),
        movie(33),
    ];
    for (order, runs) in [
        (
            "ascending",
            [(0, "0–9"), (1, "A"), (3, "F"), (5, "L"), (7, "T")],
        ),
        (
            "descending",
            [(0, "T"), (2, "L"), (4, "F"), (6, "A"), (8, "0–9")],
        ),
    ] {
        let mut q = request();
        q["filters"]["search"] = json!("the");
        q["filters"]["order"] = json!(order);
        let result = browse(pool, server, auth, &q).await;
        assert_eq!(
            result
                .items
                .iter()
                .map(|item| item.media_id)
                .collect::<Vec<_>>(),
            expected,
            "{order}"
        );
        assert_eq!(
            result.valid_sort_groups(),
            runs.map(|(start, label)| CatalogSortGroup {
                start,
                label: label.into(),
            }),
            "{order}"
        );
        expected.reverse();
    }
    Ok(())
}
