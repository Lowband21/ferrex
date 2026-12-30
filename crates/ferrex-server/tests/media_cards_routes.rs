//! Real protected-router proof for bounded presentation-only card demand.
use anyhow::Result;
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use ferrex_core::api::{
    routes::v1,
    types::{catalog_indices::AllLibraryIndicesResponse, media_cards::*},
};
use ferrex_model::{LibraryId, MediaID, MovieID, SeasonID, SeriesID};
use ferrex_server::infra::startup::NoopStartupHooks;
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};
use uuid::Uuid;
#[path = "fixtures/catalog.rs"]
mod catalog_fixture;
mod common;

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}
fn movie(n: u128) -> MediaID {
    MediaID::Movie(MovieID(id(n)))
}
fn request(ids: &[MediaID]) -> Value {
    json!({"schema_version":1,"request_id":Uuid::now_v7(),"media_ids":ids,"expected":null})
}
async fn cards(
    pool: &PgPool,
    server: &TestServer,
    auth: &str,
    ids: &[MediaID],
) -> ResolveMediaCardsResponse {
    catalog_fixture::refresh(pool).await.unwrap();
    let response = server
        .post(v1::media::RESOLVE_CARDS)
        .add_header("authorization", auth)
        .json(&request(ids))
        .await;
    response.assert_status_ok();
    let value: Value = response.json();
    serde_json::from_value(value["data"].clone()).unwrap()
}
async fn all(
    pool: &PgPool,
    server: &TestServer,
    auth: &str,
) -> AllLibraryIndicesResponse {
    catalog_fixture::refresh(pool).await.unwrap();
    let response=server.post(v1::libraries::ALL_INDICES).add_header("authorization",auth).json(&json!({"schema_version":1,"request_id":Uuid::now_v7(),"filters":{"genres":[],"sort":"title","order":"ascending"},"expected":null})).await;
    response.assert_status_ok();
    let value: Value = response.json();
    serde_json::from_value(value["data"].clone()).unwrap()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn optional_first_cards_match_a_separate_read_in_display_order(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::api::types::catalog_indices::{
        BrowsePageV1, FIRST_CARDS_V1,
    };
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
        common::create_test_account(&server, &state, "first_page_owner")
            .await?;
    let auth = format!("Bearer {token}");
    let (movies, series, hidden) =
        (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    catalog_fixture::seed(&pool, movies, series, hidden).await?;
    state.unit_of_work().content_access.update_policy(owner,owner,ferrex_core::api::types::content_access::UpdateContentAccessRequest{expected_revision:1,all_libraries:false,library_ids:vec![LibraryId(movies),LibraryId(series)]}).await?;

    catalog_fixture::refresh(&pool).await?;
    let request = |library_id: Option<Uuid>| {
        json!({
            "schema_version":1, "request_id":Uuid::now_v7(), "library_id":library_id,
            "filters":{"genres":[],"sort":"title","order":"ascending"},"expected":null
        })
    };
    // Unaware clients retain the exact index contract. A bogus hint is
    // ignored and cannot ask for an unbounded second result.
    for header in [None, Some("0"), Some("51"), Some("unknown")] {
        let mut post = server
            .post(v1::libraries::ALL_INDICES)
            .add_header("authorization", &auth);
        if let Some(header) = header {
            post = post.add_header(FIRST_CARDS_V1, header);
        }
        let response = post.json(&request(None)).await;
        response.assert_status_ok();
        let data = &response.json::<Value>()["data"];
        assert!(data.get("first_cards").is_none());
        assert!(
            !serde_json::from_value::<AllLibraryIndicesResponse>(data.clone())?
                .items
                .is_empty()
        );
    }
    for (library, n) in [(None, 50usize), (Some(movies), 7), (Some(series), 2)]
    {
        let body = request(library);
        let response = server
            .post(v1::libraries::ALL_INDICES)
            .add_header("authorization", &auth)
            .add_header(FIRST_CARDS_V1, n.to_string())
            .json(&body)
            .await;
        response.assert_status_ok();
        let BrowsePageV1 { index, first_cards } =
            serde_json::from_value(response.json::<Value>()["data"].clone())?;
        assert_eq!(first_cards.stamp, index.stamp);
        assert_eq!(first_cards.request_id, index.request_id);
        assert_eq!(body["request_id"], json!(index.request_id));
        let expected = index
            .movies
            .iter()
            .chain(&index.series)
            .take(n)
            .map(|&position| index.items[position as usize].media_id)
            .collect::<Vec<_>>();
        assert_eq!(expected.len(), n.min(index.items.len()));
        assert!(!expected.is_empty());
        let separate=server.post(v1::media::RESOLVE_CARDS).add_header("authorization",&auth)
            .json(&json!({"schema_version":1,"request_id":Uuid::now_v7(),"media_ids":expected,"expected":index.stamp})).await;
        separate.assert_status_ok();
        let other: ResolveMediaCardsResponse =
            serde_json::from_value(separate.json::<Value>()["data"].clone())?;
        assert_eq!(first_cards.items, other.items);
        assert!(first_cards.items.iter().all(|c| c.library_id.is_none_or(
            |id| id.0 != hidden && library.is_none_or(|l| l == id.0)
        )));
    }
    server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", &auth)
        .add_header(FIRST_CARDS_V1, "1")
        .json(&request(Some(hidden)))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    // Escaped strings can exceed the independent 256 KiB summary limit.
    // The regular index must remain usable even then.
    sqlx::query("UPDATE movie_references SET title=repeat(chr(1),1000) WHERE id=ANY($1)")
        .bind((1..=60).map(id).collect::<Vec<_>>()).execute(&pool).await?;
    catalog_fixture::refresh(&pool).await?;
    let large = server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", &auth)
        .add_header(FIRST_CARDS_V1, "50")
        .json(&request(Some(movies)))
        .await;
    large.assert_status_ok();
    let data = &large.json::<Value>()["data"];
    assert!(data.get("first_cards").is_none());
    assert!(
        serde_json::from_value::<AllLibraryIndicesResponse>(data.clone())?
            .complete
    );

    server
        .post(v1::libraries::ALL_INDICES)
        .add_header(FIRST_CARDS_V1, "1")
        .json(&request(None))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn native_poster_scalars_use_valid_owned_artwork_and_revision_fences(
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
        common::create_test_account(&server, &state, "poster_scalar_owner")
            .await?;
    let auth = format!("Bearer {token}");
    let (movies, series, hidden) =
        (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    catalog_fixture::seed(&pool, movies, series, hidden).await?;
    state.unit_of_work().content_access.update_policy(owner,owner,ferrex_core::api::types::content_access::UpdateContentAccessRequest{expected_revision:1,all_libraries:false,library_ids:vec![LibraryId(movies),LibraryId(series)]}).await?;
    let wanted = [movie(1), MediaID::Series(SeriesID(id(1))), movie(99998)];
    let initial = cards(&pool, &server, &auth, &wanted).await;
    assert_eq!(initial.items[0].summary.as_ref().unwrap().theme_color, None);
    assert_eq!(
        initial.items[1].summary.as_ref().unwrap().available_seasons,
        Some(1)
    );
    assert_eq!(
        initial.items[1].summary.as_ref().unwrap().number_of_seasons,
        None
    );
    assert_eq!(initial.items[2].library_id, None);
    assert_eq!(initial.items[2].summary, None);

    sqlx::query(
        "UPDATE movie_references SET theme_color='#335577' WHERE id=$1",
    )
    .bind(id(1))
    .execute(&pool)
    .await?;
    sqlx::query("UPDATE series SET theme_color='#112233' WHERE id=$1")
        .bind(id(1))
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||jsonb_build_object('number_of_seasons',5) WHERE media_kind='series' AND media_id=$1").bind(id(1)).execute(&pool).await?;
    let season = id(90001);
    // Native available_seasons counts local references, including an empty
    // season; it is not the count of seasons with a playable episode.
    sqlx::query("INSERT INTO season_references(id,series_id,library_id,season_number,tmdb_series_id) VALUES($1,$2,$3,2,2797)").bind(season).bind(id(1)).bind(series).execute(&pool).await?;
    let preparing = server
        .post(v1::media::RESOLVE_CARDS)
        .add_header("authorization", &auth)
        .json(&request(&wanted))
        .await;
    preparing.assert_status(StatusCode::CONFLICT);
    assert_eq!(
        preparing.json::<Value>()["error"]["code"],
        "catalog_index_preparing"
    );
    let updated = cards(&pool, &server, &auth, &wanted).await;
    assert!(updated.stamp.catalog_sequence > initial.stamp.catalog_sequence);
    let movie_card = updated.items[0].summary.as_ref().unwrap();
    let series_card = updated.items[1].summary.as_ref().unwrap();
    assert_eq!(updated.items[0].library_id, Some(LibraryId(movies)));
    assert_eq!(updated.items[1].library_id, Some(LibraryId(series)));
    assert_eq!(movie_card.theme_color.as_deref(), Some("#335577"));
    assert_eq!(series_card.theme_color.as_deref(), Some("#112233"));
    assert_eq!(series_card.available_seasons, Some(2));
    assert_eq!(series_card.number_of_seasons, Some(5));
    assert_eq!(updated.items[2].summary, None);

    sqlx::query("DELETE FROM season_references WHERE id=$1")
        .bind(season)
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||jsonb_build_object('number_of_seasons',NULL) WHERE media_kind='series' AND media_id=$1").bind(id(1)).execute(&pool).await?;
    let missing = cards(&pool, &server, &auth, &wanted).await;
    assert_eq!(
        missing.items[1].summary.as_ref().unwrap().available_seasons,
        Some(1)
    );
    assert_eq!(
        missing.items[1].summary.as_ref().unwrap().number_of_seasons,
        None
    );
    // A poster in normalized metadata is a real variant owned by this Series.
    // Keep that FK contract while testing snapshot precedence.
    let fallback_poster = id(90002);
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt,is_primary) VALUES($1,'poster','/fixture/series-fallback.jpg',$2,'series',100,150,0,0,true)").bind(fallback_poster).bind(id(1)).execute(&pool).await?;
    sqlx::query("INSERT INTO series_metadata(series_id,tmdb_id,name,number_of_seasons,primary_poster_image_id) VALUES($1,2797,'Fallback',9,$2)").bind(id(1)).bind(fallback_poster).execute(&pool).await?;
    let ignored: i64 =
        sqlx::query_scalar("SELECT sequence FROM catalog_index_state")
            .fetch_one(&pool)
            .await?;
    assert_eq!(
        ignored, missing.stamp.catalog_sequence,
        "snapshot null remains authoritative over normalized season counts"
    );
    sqlx::query("DELETE FROM media_metadata_snapshots WHERE media_kind='series' AND media_id=$1").bind(id(1)).execute(&pool).await?;
    let fallback = cards(&pool, &server, &auth, &wanted).await;
    assert_eq!(
        fallback.items[1].summary.as_ref().unwrap().poster_iid,
        Some(fallback_poster)
    );
    assert_eq!(
        fallback.items[1]
            .summary
            .as_ref()
            .unwrap()
            .number_of_seasons,
        Some(9)
    );

    // Equal legacy dates can have different strict Home validity. A source
    // change between them must invalidate Home even if Browse's date is equal.
    sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||jsonb_build_object('release_date','2024-01-01') WHERE media_kind='movie' AND media_id=ANY($1)").bind(vec![id(1),id(2)]).execute(&pool).await?;
    let valid = cards(&pool, &server, &auth, &wanted).await;
    sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||jsonb_build_object('release_date','2024-1-1') WHERE media_kind='movie' AND media_id=$1").bind(id(1)).execute(&pool).await?;
    let changed: i64 =
        sqlx::query_scalar("SELECT sequence FROM catalog_index_state")
            .fetch_one(&pool)
            .await?;
    assert!(changed > valid.stamp.catalog_sequence);
    catalog_fixture::refresh(&pool).await?;
    let dates: Vec<(Uuid, String, Option<String>)> = sqlx::query_as("SELECT e.media_id,e.release_date::text,e.home_release_date::text FROM catalog_index_entries e JOIN catalog_index_ready r ON r.library_id=e.library_id AND r.storage_generation=e.generation WHERE e.kind='movie' AND e.media_id=ANY($1) ORDER BY e.media_id").bind(vec![id(1),id(2)]).fetch_all(&pool).await?;
    assert_eq!(
        dates,
        vec![
            (id(1), "2024-01-01".into(), None),
            (id(2), "2024-01-01".into(), Some("2024-01-01".into()))
        ]
    );
    println!(
        "HOME_POSTER_SCALAR_EVIDENCE {}",
        json!({"typed_collision_and_owner_fields":true,"theme_and_local_season_changes_invalidate":true,"snapshot_null_blocks_normalized_fallback":true,"snapshot_removal_exposes_fallback":true,"normalized_fallback_has_owned_poster_variant":true,"home_strict_date_does_not_change_browse_date":true,"strict_validity_change_advances_sequence":true,"denied_member_has_no_poster_fields":true})
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn inspected_video_refreshes_existing_sort_groups_cards_and_filters(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::api::types::content_access::UpdateContentAccessRequest;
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
        common::create_test_account(&server, &state, "inspection_owner")
            .await?;
    let auth = format!("Bearer {token}");
    let (films, shows) = (Uuid::now_v7(), Uuid::now_v7());
    for (library, kind) in [(films, "movies"), (shows, "tvshows")] {
        sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes)
                     VALUES($1,$1::text,$2,ARRAY[$2],false,false)").bind(library).bind(kind).execute(&pool).await?;
    }
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,1,'Series')")
        .bind(id(1)).bind(shows).execute(&pool).await?;
    sqlx::query("INSERT INTO season_references(id,series_id,library_id,season_number,tmdb_series_id)
                 VALUES($1,$2,$3,1,1)").bind(id(20)).bind(id(1)).bind(shows).execute(&pool).await?;
    for n in 1..=4 {
        let film = n == 1;
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,fingerprint_mtime_ms,is_available)
                     VALUES($1,$2,$3,$4::text::media_type,$5,$5,7200000000,5000,$6)")
            .bind(id(100+n)).bind(if film {films} else {shows}).bind(id(n)).bind(if film {"movie"} else {"episode"})
            .bind(format!("/fixture/{n}.mkv")).bind(n!=4).execute(&pool).await?;
        if film {
            sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title)
                         VALUES($1,$2,$3,1,'Movie')")
                .bind(id(1)).bind(films).bind(id(101)).execute(&pool).await?;
        } else {
            sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id)
                         VALUES($1,$2,$3,$4,1,$5,1)")
                .bind(id(n)).bind(id(1)).bind(id(20)).bind(id(100+n)).bind((n-1) as i32).execute(&pool).await?;
        }
    }
    state
        .unit_of_work()
        .content_access
        .update_policy(
            owner,
            owner,
            UpdateContentAccessRequest {
                expected_revision: 1,
                all_libraries: false,
                library_ids: vec![LibraryId(films), LibraryId(shows)],
            },
        )
        .await?;

    // No legacy scan metadata. Both typed owners are already published.
    let wanted = [movie(1), MediaID::Series(SeriesID(id(1)))];
    let blank = cards(&pool, &server, &auth, &wanted).await;
    for card in &blank.items {
        let facts = &card.summary.as_ref().unwrap().facts;
        assert_eq!((facts.resolution, facts.bitrate), (None, None));
    }
    // Highest rate and height are on different episodes. The fourth file is unavailable.
    for (file, height, rate) in [
        (101, 1080, 5_200_000),
        (102, 720, 14_000_000),
        (103, 2160, 10_000_000),
        (104, 4320, 60_000_000),
    ] {
        let facts = json!({"container":"matroska","bit_rate":rate,"video":[{"index":0,
            "codec":"hevc","width":height*16/9,"height":height,"bit_depth":10,
            "chroma":"4:2:0","pixel_format":"yuv420p10le","transfer":"pq"}]});
        sqlx::query("INSERT INTO media_inspections(media_file_id,source_size,source_modified_ms,facts_version,complete,facts)
                     SELECT id,file_size,fingerprint_mtime_ms,$2,false,$3 FROM media_files WHERE id=$1")
            .bind(id(file)).bind(ferrex_transcode::inspect::FACTS_VERSION).bind(facts).execute(&pool).await?;
    }
    let filled = cards(&pool, &server, &auth, &wanted).await;
    assert!(filled.stamp.catalog_sequence > blank.stamp.catalog_sequence);
    for (item, (height, rate)) in filled
        .items
        .iter()
        .zip([(1080, 5_200_000), (2160, 14_000_000)])
    {
        let facts = &item.summary.as_ref().unwrap().facts;
        assert_eq!(
            (facts.resolution, facts.bitrate),
            (Some(height), Some(rate))
        );
    }
    let mut stale = request(&wanted);
    stale["expected"] = json!(blank.stamp);
    server
        .post(v1::media::RESOLVE_CARDS)
        .add_header("authorization", &auth)
        .json(&stale)
        .await
        .assert_status(StatusCode::CONFLICT);
    for (sort, values, labels) in [
        (
            "bitrate",
            [5_200_000, 14_000_000],
            ["5–10 Mbps", "10–20 Mbps"],
        ),
        ("resolution", [1080, 2160], ["1080p+", "2160p+"]),
    ] {
        for (order, first) in [("ascending", 0), ("descending", 1)] {
            let query = json!({"schema_version":1,"request_id":Uuid::now_v7(),
                "filters":{"genres":[],"sort":sort,"order":order},"expected":null});
            let response = server
                .post(v1::libraries::ALL_INDICES)
                .add_header("authorization", &auth)
                .json(&query)
                .await;
            response.assert_status_ok();
            let page: AllLibraryIndicesResponse = serde_json::from_value(
                response.json::<Value>()["data"].clone(),
            )?;
            assert_eq!(page.stamp, filled.stamp);
            assert_eq!(page.items[0].media_id, wanted[first]);
            assert_eq!(
                page.valid_sort_values(),
                [Some(values[first]), Some(values[1 - first])]
            );
            assert_eq!(page.valid_sort_groups()[0].label, labels[first]);
            assert_eq!(page.valid_sort_groups()[1].label, labels[1 - first]);
        }
    }
    let query = json!({"schema_version":1,"request_id":Uuid::now_v7(),
        "filters":{"genres":[],"sort":"bitrate","order":"ascending","resolution_range":{"min":2160,"max":2160}},"expected":null});
    let filtered = server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", &auth)
        .json(&query)
        .await;
    filtered.assert_status_ok();
    let page: AllLibraryIndicesResponse =
        serde_json::from_value(filtered.json::<Value>()["data"].clone())?;
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].media_id, wanted[1]);
    assert_eq!(page.sort_values, [Some(14_000_000)]);
    // The per-library endpoints address positions in the cached archive.
    // They must support the same two series sorts and resolution filter.
    for sort in ["bitrate", "resolution"] {
        let path =
            v1::libraries::SORTED_INDICES.replace("{id}", &shows.to_string());
        let response = server
            .get(&format!("{path}?sort={sort}&order=desc"))
            .add_header("authorization", &auth)
            .await;
        response.assert_status_ok();
        let path =
            v1::libraries::FILTERED_INDICES.replace("{id}", &shows.to_string());
        let filtered = server.post(&path).add_header("authorization",&auth)
            .json(&json!({"genres":[],"sort":sort,"order":"descending","resolution_range":{"min":2160,"max":2160}}))
            .await;
        filtered.assert_status_ok();
        let mut bytes = rkyv::util::AlignedVec::<16>::new();
        bytes.extend_from_slice(filtered.as_bytes());
        let answer = rkyv::from_bytes::<
            ferrex_core::api::types::IndicesResponse,
            rkyv::rancor::Error,
        >(&bytes)?;
        assert_eq!(answer.indices, [0]);
    }

    // Replacing the highest-rate episode with a same-size file retires
    // only its inspection. Removing the remaining inspection then leaves
    // no eligible video, even though an unavailable 4320p copy exists.
    sqlx::query("UPDATE media_files SET fingerprint_mtime_ms=6000 WHERE id=$1")
        .bind(id(102))
        .execute(&pool)
        .await?;
    let changed = cards(&pool, &server, &auth, &wanted).await;
    let series = &changed.items[1].summary.as_ref().unwrap().facts;
    assert_eq!(
        (series.resolution, series.bitrate),
        (Some(2160), Some(10_000_000))
    );
    sqlx::query("DELETE FROM media_inspections WHERE media_file_id=$1")
        .bind(id(103))
        .execute(&pool)
        .await?;
    let changed = cards(&pool, &server, &auth, &wanted).await;
    let series = &changed.items[1].summary.as_ref().unwrap().facts;
    assert_eq!((series.resolution, series.bitrate), (None, None));
    drop(server);
    drop(state);
    pool.close().await;
    Ok(())
}

async fn wait_for_relation(pool: &PgPool, relation: &str) -> Result<()> {
    for _ in 0..200 {
        let waiting=sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM pg_locks l JOIN pg_stat_activity a ON a.pid=l.pid WHERE a.datname=current_database() AND l.relation=$1::regclass AND NOT l.granted)").bind(relation).fetch_one(pool).await?;
        if waiting {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    anyhow::bail!("card request did not reach relation barrier {relation}")
}
async fn wait_for_statement(pool: &PgPool, prefix: &str) -> Result<()> {
    for _ in 0..200 {
        let waiting=sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE $1)").bind(format!("{prefix}%")).fetch_one(pool).await?;
        if waiting {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    anyhow::bail!("sequence writer did not reach row-lock barrier {prefix}")
}
fn plan_relations(
    value: &Value,
    names: &mut std::collections::BTreeSet<String>,
) {
    if let Some(object) = value.as_object() {
        if let Some(name) = object.get("Relation Name").and_then(Value::as_str)
        {
            names.insert(name.to_owned());
        }
        for value in object.values() {
            plan_relations(value, names);
        }
    } else if let Some(array) = value.as_array() {
        for value in array {
            plan_relations(value, names);
        }
    }
}

fn has_typed_index_condition(value: &Value) -> bool {
    match value {
        Value::Object(object) => {
            object
                .get("Index Cond")
                .and_then(Value::as_str)
                .is_some_and(|condition| {
                    condition.contains("kind") && condition.contains("media_id")
                })
                || object.values().any(has_typed_index_condition)
        }
        Value::Array(array) => array.iter().any(has_typed_index_condition),
        _ => false,
    }
}

fn assert_bounded_card_lookup(value: &Value, demand: u64) {
    if let Some(object) = value.as_object() {
        if object.get("Relation Name").and_then(Value::as_str)
            == Some("catalog_index_entries")
        {
            assert!(matches!(
                object.get("Node Type").and_then(Value::as_str),
                Some("Index Scan" | "Bitmap Heap Scan")
            ));
            assert_eq!(object["Actual Loops"].as_u64(), Some(demand));
            assert!(object["Actual Rows"].as_u64().unwrap() <= 1);
            assert!(has_typed_index_condition(value));
        }
        for value in object.values() {
            assert_bounded_card_lookup(value, demand);
        }
    } else if let Some(array) = value.as_array() {
        for value in array {
            assert_bounded_card_lookup(value, demand);
        }
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn card_summaries_with_poster_scalars_preserve_scale_artwork_bounds_and_disclosure_fences(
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
        common::create_test_account(&server, &state, "card_owner").await?;
    let auth = format!("Bearer {token}");
    let movies = Uuid::now_v7();
    let series = Uuid::now_v7();
    let hidden = Uuid::now_v7();
    catalog_fixture::seed(&pool, movies, series, hidden).await?;
    state.unit_of_work().content_access.update_policy(owner,owner,ferrex_core::api::types::content_access::UpdateContentAccessRequest{expected_revision:1,all_libraries:false,library_ids:vec![LibraryId(movies),LibraryId(series)]}).await?;
    server
        .post(v1::media::RESOLVE_CARDS)
        .json(&request(&[movie(1)]))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let capability = server
        .get(v1::libraries::INDEX_CAPABILITIES)
        .add_header("authorization", &auth)
        .await;
    capability.assert_status_ok();
    let capability: Value = capability.json();
    assert_eq!(capability["data"]["card_summaries_v1"], true);
    let fifty = (1..=50).map(movie).collect::<Vec<_>>();
    let start = Instant::now();
    let initial = cards(&pool, &server, &auth, &fifty).await;
    let cold_ms = start.elapsed().as_secs_f64() * 1000.0;
    let initial_index = all(&pool, &server, &auth).await;
    assert_eq!(initial.stamp, initial_index.stamp);
    assert_eq!(initial_index.items.len(), 3210);
    let logical_bytes:i64=sqlx::query_scalar("SELECT sum(octet_length(payload::text))::bigint FROM media_metadata_snapshots").fetch_one(&pool).await?;
    let mut warm_ms = Vec::new();
    let mut response_bytes = 0;
    for _ in 0..20 {
        let body = request(&fifty);
        let started = Instant::now();
        let response = server
            .post(v1::media::RESOLVE_CARDS)
            .add_header("authorization", &auth)
            .json(&body)
            .await;
        response.assert_status_ok();
        warm_ms.push(started.elapsed().as_secs_f64() * 1000.0);
        let value: Value = response.json();
        response_bytes = serde_json::to_vec(&value)?.len();
        assert_eq!(value["data"]["request_id"], body["request_id"]);
        for item in value["data"]["items"].as_array().unwrap() {
            let summary = item["summary"].as_object().unwrap();
            assert_eq!(
                summary
                    .keys()
                    .map(String::as_str)
                    .collect::<std::collections::BTreeSet<_>>(),
                [
                    "title",
                    "year",
                    "synopsis",
                    "poster_iid",
                    "backdrop_iid",
                    "theme_color",
                    "available_seasons",
                    "number_of_seasons",
                    "facts",
                ]
                .into_iter()
                .collect()
            );
        }
        assert!(
            !String::from_utf8(serde_json::to_vec(&value)?)?
                .contains("Fixture actor")
        );
        assert!(
            response_bytes < 32 * 1024
                && response_bytes < MEDIA_CARDS_MAX_RESPONSE_BYTES
        );
    }
    // Authorization and typed collision preserve order and actual ownership.
    let ids = [
        MediaID::Series(SeriesID(id(1))),
        movie(1),
        movie(2),
        movie(99998),
        movie(88888),
    ];
    let resolved = cards(&pool, &server, &auth, &ids).await;
    assert_eq!(
        resolved
            .items
            .iter()
            .map(|item| item.media_id)
            .collect::<Vec<_>>(),
        ids
    );
    assert_eq!(resolved.items[0].library_id, Some(LibraryId(series)));
    assert_eq!(resolved.items[1].library_id, Some(LibraryId(movies)));
    let series_facts = &resolved.items[0].summary.as_ref().unwrap().facts;
    assert_eq!(series_facts.runtime_minutes, None);
    assert_eq!(series_facts.bitrate, None);
    assert_eq!(series_facts.file_size, Some(12_797));
    assert_eq!(series_facts.resolution, Some(1080));
    assert_eq!(
        resolved.items[1].summary.as_ref().unwrap().facts,
        MediaCardFacts {
            runtime_minutes: Some(1),
            rating_tenths: Some(10),
            content_rating: Some("PG".into()),
            resolution: Some(1080),
            bitrate: Some(1_001),
            file_size: Some(10_001),
            genres: vec!["Action".into()],
        }
    );
    assert_eq!(
        resolved.items[0].summary.as_ref().unwrap().title,
        "Catalogue 2797"
    );
    assert_eq!(
        resolved.items[1].summary.as_ref().unwrap().title,
        "Catalogue 0001"
    );
    for item in &resolved.items[3..] {
        assert!(item.library_id.is_none() && item.summary.is_none());
    }
    // Warm HTTP demand completes while all rich metadata/credit tables are locked.
    let mut rich_lock = pool.begin().await?;
    sqlx::query("LOCK TABLE media_metadata_snapshots,movie_metadata,series_metadata,movie_cast,movie_recommendations,series_cast,series_recommendations IN ACCESS EXCLUSIVE MODE").execute(&mut *rich_lock).await?;
    let without_rich = tokio::time::timeout(
        Duration::from_secs(2),
        cards(&pool, &server, &auth, &fifty),
    )
    .await?;
    assert_eq!(without_rich.items, initial.items);
    rich_lock.rollback().await?;
    let explain = format!(
        "EXPLAIN (ANALYZE,BUFFERS,FORMAT JSON) {}",
        include_str!(
            "../../ferrex-core/src/database/repositories/indices/cards.sql"
        )
    );
    let plan = sqlx::query(&explain)
        .bind(vec!["movie"; 50])
        .bind((1..=50).map(id).collect::<Vec<_>>())
        .bind(vec![movies, series])
        .bind(200i32)
        .fetch_one(&pool)
        .await?
        .get::<Value, _>(0);
    let mut relations = std::collections::BTreeSet::new();
    plan_relations(&plan, &mut relations);
    assert_eq!(
        relations,
        [
            "catalog_index_entries".to_owned(),
            "catalog_index_ready".to_owned()
        ]
        .into_iter()
        .collect()
    );
    assert_bounded_card_lookup(&plan, 50);
    // Old capability responses remain a safe false default for new clients.
    let mut legacy = capability["data"].clone();
    legacy.as_object_mut().unwrap().remove("card_summaries_v1");
    let legacy:ferrex_core::api::types::catalog_indices::CatalogIndicesCapabilities=serde_json::from_value(legacy)?;
    assert!(!legacy.card_summaries_v1);
    for bad in [
        json!({"request_id":Uuid::nil()}),
        json!({"media_ids":[]}),
        json!({"media_ids":[movie(1),movie(1)]}),
        json!({"media_ids":[movie(0)]}),
        json!({"media_ids":[MediaID::Season(SeasonID(id(1)))]}),
        json!({"media_ids":(1..=51).map(movie).collect::<Vec<_>>()}),
    ] {
        let mut body = request(&[movie(1)]);
        for (k, v) in bad.as_object().unwrap() {
            body[k] = v.clone();
        }
        server
            .post(v1::media::RESOLVE_CARDS)
            .add_header("authorization", &auth)
            .json(&body)
            .await
            .assert_status(StatusCode::BAD_REQUEST);
    }
    let mut bad = request(&[movie(1)]);
    bad["schema_version"] = json!(2);
    server
        .post(v1::media::RESOLVE_CARDS)
        .add_header("authorization", &auth)
        .json(&bad)
        .await
        .assert_status(StatusCode::CONFLICT);
    for field in [
        "account_id",
        "server_id",
        "policy_revision",
        "corpus_revision",
        "catalog_sequence",
        "watch_sequence",
    ] {
        let mut body = request(&[movie(1)]);
        body["expected"] = serde_json::to_value(&initial.stamp)?;
        body["expected"][field] = if field.ends_with("_id") {
            json!(Uuid::now_v7())
        } else {
            json!(body["expected"][field].as_i64().unwrap() + 1)
        };
        server
            .post(v1::media::RESOLVE_CARDS)
            .add_header("authorization", &auth)
            .json(&body)
            .await
            .assert_status(StatusCode::CONFLICT);
    }
    // Snapshot artwork wins over normalized metadata; explicit nulls stay null.
    for (iid, kind, media, variant) in [
        (80001, "movie", 1, "poster"),
        (80002, "movie", 1, "backdrop"),
        (80003, "movie", 1, "poster"),
        (80004, "series", 1, "poster"),
        (80005, "series", 1, "backdrop"),
    ] {
        sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,$2::image_variant,$3,$4,$5::media_type,100,150,0,0)").bind(id(iid)).bind(variant).bind(format!("/fixture/{iid}.jpg")).bind(id(media)).bind(kind).execute(&pool).await?;
    }
    sqlx::query("INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,release_date,overview,primary_poster_image_id,primary_backdrop_image_id) VALUES($1,$2,1,1,'Relational','1999-01-01','relational summary',$3,$4)").bind(id(1)).bind(movies).bind(id(80003)).bind(id(80002)).execute(&pool).await?;
    sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||jsonb_build_object('primary_poster_iid',$1::text,'primary_backdrop_iid',$2::text,'overview',$3::text,'cast','invalid full model type') WHERE media_kind='movie' AND media_id=$4").bind(id(80001).to_string()).bind(id(80002).to_string()).bind("🌌".repeat(250)).bind(id(1)).execute(&pool).await?;
    sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||jsonb_build_object('primary_poster_iid',$1::text,'primary_backdrop_iid',$2::text) WHERE media_kind='series' AND media_id=$3").bind(id(80004).to_string()).bind(id(80005).to_string()).bind(id(1)).execute(&pool).await?;
    let mut stale = request(&[movie(1)]);
    stale["expected"] = serde_json::to_value(&initial.stamp)?;
    server
        .post(v1::media::RESOLVE_CARDS)
        .add_header("authorization", &auth)
        .json(&stale)
        .await
        .assert_status(StatusCode::CONFLICT);
    let artwork = cards(&pool, &server, &auth, &ids[..2]).await;
    let series_art = artwork.items[0].summary.as_ref().unwrap();
    assert_eq!(series_art.poster_iid, Some(id(80004)));
    assert_eq!(series_art.backdrop_iid, Some(id(80005)));
    let art = artwork.items[1].summary.as_ref().unwrap();
    assert_eq!(art.poster_iid, Some(id(80001)));
    assert_eq!(art.backdrop_iid, Some(id(80002)));
    assert_eq!(art.synopsis.as_ref().unwrap().chars().count(), 200);
    assert_eq!(art.year, Some(2001));
    sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||'{\"primary_poster_iid\":null,\"primary_backdrop_iid\":null,\"overview\":null}'::jsonb WHERE media_kind='movie' AND media_id=$1").bind(id(1)).execute(&pool).await?;
    let nulls = cards(&pool, &server, &auth, &[movie(1)]).await;
    let nulls = nulls.items[0].summary.as_ref().unwrap();
    assert!(
        nulls.poster_iid.is_none()
            && nulls.backdrop_iid.is_none()
            && nulls.synopsis.is_none()
    );
    sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||'{\"primary_poster_iid\":\"bad-uuid\"}'::jsonb WHERE media_kind='movie' AND media_id=$1").bind(id(1)).execute(&pool).await?;
    assert!(
        cards(&pool, &server, &auth, &[movie(1)]).await.items[0]
            .summary
            .as_ref()
            .unwrap()
            .poster_iid
            .is_none()
    );
    sqlx::query("DELETE FROM media_metadata_snapshots WHERE media_kind='movie' AND media_id=$1").bind(id(1)).execute(&pool).await?;
    let fallback = cards(&pool, &server, &auth, &[movie(1)]).await;
    let fallback = fallback.items[0].summary.as_ref().unwrap();
    assert_eq!(fallback.poster_iid, Some(id(80003)));
    assert_eq!(fallback.year, Some(1999));
    assert_eq!(fallback.synopsis.as_deref(), Some("relational summary"));
    sqlx::query("UPDATE movie_metadata SET primary_poster_image_id=$1 WHERE movie_id=$2").bind(id(80001)).bind(id(1)).execute(&pool).await?;
    assert_eq!(
        cards(&pool, &server, &auth, &[movie(1)]).await.items[0]
            .summary
            .as_ref()
            .unwrap()
            .poster_iid,
        Some(id(80001))
    );
    // Metadata absence is honest optional data, not a fabricated canonical Media.
    sqlx::query("DELETE FROM media_metadata_snapshots WHERE media_kind='movie' AND media_id=$1").bind(id(3)).execute(&pool).await?;
    let unknown = cards(&pool, &server, &auth, &[movie(3)]).await;
    let unknown = unknown.items[0].summary.as_ref().unwrap();
    assert_eq!(unknown.title, "Catalogue 0003");
    assert!(
        unknown.year.is_none()
            && unknown.synopsis.is_none()
            && unknown.poster_iid.is_none()
    );
    // Physical availability removes only the matching typed identity.
    sqlx::query("UPDATE media_files SET tombstoned_at=now() WHERE id=$1")
        .bind(id(10001))
        .execute(&pool)
        .await?;
    let availability = cards(&pool, &server, &auth, &ids[..2]).await;
    assert!(availability.items[0].summary.is_some());
    assert!(
        availability.items[1].summary.is_none()
            && availability.items[1].library_id.is_none()
    );
    sqlx::query("UPDATE media_files SET is_available=false WHERE id=$1")
        .bind(id(12797))
        .execute(&pool)
        .await?;
    assert!(
        cards(&pool, &server, &auth, &ids[..1]).await.items[0]
            .summary
            .is_none()
    );
    // Encoded envelope rejection is atomic; splitting the valid IDs succeeds.
    // Escaping exercises encoded bytes within the canonical 1000-char SQL bound.
    sqlx::query(
        "UPDATE movie_references SET title=repeat(chr(1),1000) WHERE id=ANY($1)",
    )
    .bind((10..=59).map(id).collect::<Vec<_>>())
    .execute(&pool)
    .await?;
    catalog_fixture::refresh(&pool).await?;
    let large = (10..=59).map(movie).collect::<Vec<_>>();
    server
        .post(v1::media::RESOLVE_CARDS)
        .add_header("authorization", &auth)
        .json(&request(&large))
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    assert_eq!(
        cards(&pool, &server, &auth, &large[..10]).await.items.len(),
        10
    );
    // Sequence writers wait behind the complete response preparation fence.
    for relation in ["catalog_index_state", "catalog_index_watch_sequence"] {
        let mut blocker = pool.begin().await?;
        sqlx::query(
            "LOCK TABLE catalog_index_entries IN ACCESS EXCLUSIVE MODE",
        )
        .execute(&mut *blocker)
        .await?;
        let late_body = request(&[movie(2)]);
        let late = server
            .post(v1::media::RESOLVE_CARDS)
            .add_header("authorization", &auth)
            .json(&late_body);
        let writer = async {
            wait_for_relation(&pool, "catalog_index_entries").await?;
            if relation == "catalog_index_state" {
                sqlx::query(
                    "UPDATE catalog_index_state SET sequence=sequence+1",
                )
                .execute(&pool)
                .await?;
            } else {
                sqlx::query("UPDATE catalog_index_watch_sequence SET sequence=sequence+1 WHERE account_id=$1").bind(owner).execute(&pool).await?;
            }
            Ok::<_, anyhow::Error>(())
        };
        let release = async {
            wait_for_statement(
                &pool,
                &format!("UPDATE {relation} SET sequence"),
            )
            .await?;
            blocker.commit().await?;
            Ok::<_, anyhow::Error>(())
        };
        let (late, writer, release) = tokio::join!(late, writer, release);
        writer?;
        release?;
        late.assert_status_ok();
    }
    // A blocked set query respects the whole-request deadline.
    let mut blocker = pool.begin().await?;
    sqlx::query("LOCK TABLE catalog_index_entries IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocker)
        .await?;
    let started = Instant::now();
    server
        .post(v1::media::RESOLVE_CARDS)
        .add_header("authorization", &auth)
        .json(&request(&[movie(2)]))
        .await
        .assert_status(StatusCode::CONFLICT);
    let timeout_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert!(timeout_ms >= 4000.0 && timeout_ms < 7000.0);
    blocker.rollback().await?;
    // Revoke after the middleware captured authority and while the set query waits.
    let mut blocker = pool.begin().await?;
    sqlx::query("LOCK TABLE catalog_index_entries IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocker)
        .await?;
    let late_body = request(&[movie(2)]);
    let late = server
        .post(v1::media::RESOLVE_CARDS)
        .add_header("authorization", &auth)
        .json(&late_body);
    let revoke = async {
        wait_for_relation(&pool, "catalog_index_entries").await?;
        state.unit_of_work().content_access.update_policy(owner,owner,ferrex_core::api::types::content_access::UpdateContentAccessRequest{expected_revision:2,all_libraries:false,library_ids:vec![]}).await?;
        Ok::<_, anyhow::Error>(())
    };
    let release = async {
        wait_for_statement(
            &pool,
            "SELECT revision FROM account_content_policies",
        )
        .await?;
        blocker.commit().await?;
        Ok::<_, anyhow::Error>(())
    };
    let (late, revoke, release) = tokio::join!(late, revoke, release);
    revoke?;
    release?;
    late.assert_status_ok();
    let denied = cards(&pool, &server, &auth, &[movie(2)]).await;
    assert!(
        denied.items[0].summary.is_none()
            && denied.items[0].library_id.is_none()
    );
    warm_ms.sort_by(f64::total_cmp);
    let evidence = json!({"fixture_records":3210,"logical_metadata_bytes":logical_bytes,"card_50_response_bytes":response_bytes,"initial_with_explicit_background_refresh_ms":cold_ms,"warm_card_http_20_median_ms":warm_ms[10],"warm_card_http_20_p95_ms":warm_ms[18],"warm_card_sql_plan":plan,"warm_card_sql_relations":relations,"blocked_request_timeout_ms":timeout_ms,"rich_table_lock_proof":true,"catalog_writer_ordered_after_response":true,"watch_writer_ordered_after_response":true,"grant_revocation_ordered_after_response":true});
    println!("MEDIA_CARD_EVIDENCE {evidence}");
    if let Ok(path) = std::env::var("FERREX_CARD_EVIDENCE") {
        std::fs::write(path, serde_json::to_vec_pretty(&evidence)?)?;
    }
    Ok(())
}
