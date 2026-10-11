//! Protected single-library Browse must retain server-owned Save authority.
use anyhow::Result;
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use ferrex_core::api::{
    routes::v1,
    types::{catalog_indices::*, collection_authoring::*},
};
use ferrex_model::{LibraryId, MediaID, MovieID, SeriesID};
use ferrex_server::infra::startup::NoopStartupHooks;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{net::SocketAddr, time::Duration};
use uuid::Uuid;
#[path = "fixtures/catalog.rs"]
mod catalog_fixture;
mod common;

fn request(library: Option<Uuid>) -> Value {
    let mut body = json!({"schema_version":1,"request_id":Uuid::now_v7(),
        "filters":{"genres":[],"sort":"title","order":"ascending"},"expected":null});
    if let Some(library) = library {
        body["library_id"] = json!(library);
    }
    body
}
async fn browse(
    pool: &PgPool,
    server: &TestServer,
    auth: &str,
    body: &Value,
) -> AllLibraryIndicesResponse {
    catalog_fixture::refresh(pool).await.unwrap();
    let response = server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", auth)
        .json(body)
        .await;
    response.assert_status_ok();
    let value: Value = response.json();
    serde_json::from_value(value["data"].clone()).unwrap()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn scoped_indices_counts_observation_save_and_authority(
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
        common::create_test_account(&server, &state, "scoped_owner").await?;
    let auth = format!("Bearer {token}");
    let (movies, series, hidden, empty) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    catalog_fixture::seed(&pool, movies, series, hidden).await?;
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,'Empty','movies',ARRAY['empty'],false,false)")
        .bind(empty).execute(&pool).await?;
    state.unit_of_work().content_access.update_policy(owner,owner,
        ferrex_core::api::types::content_access::UpdateContentAccessRequest {
            expected_revision:1, all_libraries:false,
            library_ids:vec![LibraryId(movies),LibraryId(series),LibraryId(empty)]
        }).await?;
    server
        .post(v1::libraries::ALL_INDICES)
        .json(&request(Some(movies)))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let cap = server
        .get(v1::libraries::INDEX_CAPABILITIES)
        .add_header("authorization", &auth)
        .await;
    cap.assert_status_ok();
    let mut cap: Value = cap.json();
    assert_eq!(cap["data"]["library_scoped_indices_v1"], true);
    cap["data"]
        .as_object_mut()
        .unwrap()
        .remove("library_scoped_indices_v1");
    assert!(
        !serde_json::from_value::<CatalogIndicesCapabilities>(
            cap["data"].clone()
        )?
        .library_scoped_indices_v1
    );
    let legacy: AllLibraryIndicesRequest =
        serde_json::from_value(request(None))?;
    assert!(legacy.library_id.is_none());
    assert!(serde_json::to_value(legacy)?.get("library_id").is_none());
    let all = browse(&pool, &server, &auth, &request(None)).await;
    assert_eq!(all.items.len(), 3210);
    let mut explicit_none = request(None);
    explicit_none["library_id"] = Value::Null;
    assert_eq!(
        browse(&pool, &server, &auth, &explicit_none).await.items,
        all.items
    );
    let mut accepted = vec![];
    for (library, total, matched) in [(movies, 2796, 1398), (series, 414, 207)]
    {
        let mut body = request(Some(library));
        body["expected"] = serde_json::to_value(&all.stamp)?;
        let unfiltered = browse(&pool, &server, &auth, &body).await;
        assert_eq!(unfiltered.stamp, all.stamp);
        assert!(unfiltered.complete);
        assert_eq!(unfiltered.items.len(), total);
        assert!(
            unfiltered
                .items
                .iter()
                .all(|item| item.library_id == LibraryId(library))
        );
        assert_eq!(
            unfiltered.counts.movies.total,
            if library == movies { total } else { 0 }
        );
        assert_eq!(
            unfiltered.counts.series.total,
            if library == series { total } else { 0 }
        );
        assert_eq!(unfiltered.counts.movies.matched, unfiltered.movies.len());
        assert_eq!(unfiltered.counts.series.matched, unfiltered.series.len());
        assert_eq!(
            unfiltered.items[0].media_id,
            if library == movies {
                MediaID::Movie(MovieID(Uuid::from_u128(1)))
            } else {
                MediaID::Series(SeriesID(Uuid::from_u128(1)))
            }
        );
        body["filters"]["genres"] = json!(["Action"]);
        body["filters"]["order"] = json!("descending");
        let scoped = browse(&pool, &server, &auth, &body).await;
        assert_eq!(scoped.items.len(), matched);
        assert_eq!(
            scoped.counts.movies.total + scoped.counts.series.total,
            total
        );
        let query = scoped.normalized_query.as_ref().unwrap();
        assert_eq!(query.filters.library_ids, vec![library]);
        let observation = scoped.observation.as_ref().unwrap();
        assert_eq!(observation.member_count, matched);
        assert_eq!(observation.authority.server_id, all.stamp.server_id);
        assert_eq!(
            observation.authority.policy_revision,
            all.stamp.policy_revision
        );
        assert_eq!(
            observation.authority.corpus_revision,
            all.stamp.corpus_revision
        );
        let input = json!({"kind":"expression","query":query});
        let preview = server
            .post(v1::collections::BROWSE_PREVIEW)
            .add_header("authorization", &auth)
            .json(&json!({"schema_version":1,"input":input}))
            .await;
        preview.assert_status_ok();
        let preview: Value = preview.json();
        let preview: BrowseCollectionPreview =
            serde_json::from_value(preview["data"].clone())?;
        assert!(preview.complete);
        assert_eq!(&preview.observation, observation);
        assert_eq!(preview.normalized_query.filters.library_ids, vec![library]);
        let saved = server.post(v1::collections::BROWSE_CREATE)
            .add_header("authorization",&auth)
            .json(&json!({"schema_version":1,"operation_id":Uuid::now_v7(),"title":"Scoped selection",
                "input":input,"expected_observation":observation})).await;
        saved.assert_status_ok();
        let saved: Value = saved.json();
        let receipt: CollectionAuthoringReceipt =
            serde_json::from_value(saved["data"].clone())?;
        assert_eq!(receipt.member_count, matched);
        assert_eq!(
            receipt.membership_hash,
            observation.ordered_membership_hash
        );
        let stored: Value = sqlx::query_scalar("SELECT query_json FROM collection_browse_queries WHERE collection_id=$1")
            .bind(receipt.collection_id.0).fetch_one(&pool).await?;
        assert_eq!(stored, serde_json::to_value(query)?);
        let members = server
            .get(&v1::collections::AUTHORING_MEMBERS.replace(
                "{collection_id}",
                &receipt.collection_id.0.to_string(),
            ))
            .add_header("authorization", &auth)
            .await;
        members.assert_status_ok();
        let members: Value = members.json();
        let members: CollectionEditableSnapshot =
            serde_json::from_value(members["data"].clone())?;
        assert!(members.complete);
        assert_eq!(
            members
                .items
                .iter()
                .map(|item| item.media_id.unwrap())
                .collect::<Vec<_>>(),
            scoped
                .items
                .iter()
                .map(|item| item.media_id)
                .collect::<Vec<_>>()
        );
        accepted.push(json!({"library_id":library,"total":total,"matched":matched,
            "query_scope":query.filters.library_ids,"browse_preview_save_membership_hash":receipt.membership_hash}));
    }
    let empty_result =
        browse(&pool, &server, &auth, &request(Some(empty))).await;
    assert!(empty_result.complete && empty_result.items.is_empty());
    assert_eq!(
        empty_result.counts.movies.total + empty_result.counts.series.total,
        0
    );
    assert_eq!(
        empty_result.normalized_query.unwrap().filters.library_ids,
        vec![empty]
    );
    assert_eq!(empty_result.observation.unwrap().member_count, 0);
    let mut errors = vec![];
    for library in [hidden, Uuid::now_v7(), Uuid::nil()] {
        let denied = server
            .post(v1::libraries::ALL_INDICES)
            .add_header("authorization", &auth)
            .json(&request(Some(library)))
            .await;
        denied.assert_status(StatusCode::NOT_FOUND);
        errors.push(denied.json::<Value>());
    }
    assert!(errors.windows(2).all(|pair| pair[0] == pair[1]));
    for field in [
        "account_id",
        "server_id",
        "policy_revision",
        "corpus_revision",
        "catalog_sequence",
        "watch_sequence",
    ] {
        let mut stale = request(Some(movies));
        stale["expected"] = serde_json::to_value(&all.stamp)?;
        stale["expected"][field] = if field.ends_with("_id") {
            json!(Uuid::now_v7())
        } else {
            json!(stale["expected"][field].as_i64().unwrap() + 1)
        };
        server
            .post(v1::libraries::ALL_INDICES)
            .add_header("authorization", &auth)
            .json(&stale)
            .await
            .assert_status(StatusCode::CONFLICT);
    }
    // Scope narrowing does not bypass the existing late-authority disclosure fence.
    let mut blocker = pool.begin().await?;
    sqlx::query("LOCK TABLE catalog_index_state IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocker)
        .await?;
    let late_body = request(Some(movies));
    let late = server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", &auth)
        .json(&late_body);
    let revoke = async {
        let mut waiting = false;
        for _ in 0..200 {
            waiting = sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE '%catalog_index_prepare%')")
                .fetch_one(&pool).await?;
            if waiting {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        anyhow::ensure!(
            waiting,
            "scoped index did not reach authority barrier"
        );
        state.unit_of_work().content_access.update_policy(owner,owner,
            ferrex_core::api::types::content_access::UpdateContentAccessRequest {
                expected_revision:2,all_libraries:false,library_ids:vec![]}).await?;
        blocker.commit().await?;
        Ok::<_, anyhow::Error>(())
    };
    let (late, revoke) = tokio::join!(late, revoke);
    revoke?;
    late.assert_status(StatusCode::CONFLICT);
    server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", &auth)
        .json(&request(Some(movies)))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    assert!(
        browse(&pool, &server, &auth, &request(None))
            .await
            .items
            .is_empty()
    );
    let evidence = json!({"fixture_records":3210,"legacy_omitted_scope":true,"explicit_null_scope":true,
        "capability_default_false":true,"scoped_save_parity":accepted,"empty_permitted_library":true,
        "unknown_denied_nil_indistinguishable":true,"full_stamp_fields_checked":6,"late_revocation_rejected":true});
    println!("SCOPED_INDEX_EVIDENCE {evidence}");
    if let Ok(path) = std::env::var("FERREX_SCOPED_INDEX_EVIDENCE") {
        std::fs::write(path, serde_json::to_vec_pretty(&evidence)?)?;
    }
    Ok(())
}
