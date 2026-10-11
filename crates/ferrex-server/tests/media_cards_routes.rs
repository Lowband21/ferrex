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
async fn card_summaries_scale_artwork_bounds_and_disclosure_fences(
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
                ["title", "year", "synopsis", "poster_iid", "backdrop_iid"]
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
