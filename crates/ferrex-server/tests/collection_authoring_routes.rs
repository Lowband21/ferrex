//! Real protected-router contract; no stub authentication or provider calls.
use anyhow::Result;
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use ferrex_core::api::{
    routes::v1,
    types::{collection_authoring::*, collections::*},
};
use ferrex_server::infra::startup::NoopStartupHooks;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use uuid::Uuid;
mod common;
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn protected_authoring_roundtrip_receipt_and_snapshot_routes(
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
        common::create_test_account(&server, &state, "browse_http").await?;
    let (_, foreign) =
        common::create_test_account(&server, &state, "browse_foreign").await?;
    let auth = format!("Bearer {token}");
    let foreign = format!("Bearer {foreign}");
    let library = Uuid::now_v7();
    let media = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Browse','movies',ARRAY['/fixture'])").bind(library).execute(&pool).await?;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,technical_metadata) VALUES($1,$2,$3,'movie','/fixture/browse.mkv','browse.mkv',100,'{\"height\":1080}')").bind(file).bind(library).bind(media).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,765,'Moon voyage',1)").bind(media).bind(library).bind(file).execute(&pool).await?;
    // NoopStartupHooks keeps the catalog publisher off. A Browse
    // collection reads the published index, including in directory replies.
    {
        use ferrex_core::database::catalog_projection::{publish, stage_next};
        let mut connection = pool.acquire().await?;
        while let Some(staged) = stage_next(&mut connection).await? {
            publish(&pool, staged).await?;
        }
    }
    server
        .get(v1::collections::AUTHORING_CAPABILITIES)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let cap = server
        .get(v1::collections::AUTHORING_CAPABILITIES)
        .add_header("authorization", &auth)
        .await;
    cap.assert_status_ok();
    let cap: Value = cap.json();
    let cap: CollectionAuthoringCapabilities =
        serde_json::from_value(cap["data"].clone())?;
    assert!(cap.browse_query_v1);
    assert!(cap.atomic_edit_v1);
    assert!(cap.live_order_v1);
    assert!(cap.live_order_intent_v1);
    let input = json!({ "kind":"library_controls", "library_id":library, "filters":{ "media_type":"movie", "genres":[], "year_range":null, "rating_range":null, "resolution_range":{ "min":961, "max":1344} , "watch_status":null, "search":null, "sort":"file_size", "order":"ascending"} } );
    let request = json!({ "schema_version":1, "input":input} );
    let p = server
        .post(v1::collections::BROWSE_PREVIEW)
        .add_header("authorization", &auth)
        .json(&request)
        .await;
    p.assert_status_ok();
    let p: Value = p.json();
    let p: BrowseCollectionPreview = serde_json::from_value(p["data"].clone())?;
    assert_eq!(p.observation.member_count, 1);
    let mut unknown = request.clone();
    unknown["schema_version"] = json!(2);
    server
        .post(v1::collections::BROWSE_PREVIEW)
        .add_header("authorization", &auth)
        .json(&unknown)
        .await
        .assert_status(StatusCode::CONFLICT);
    let mut lossy = request.clone();
    lossy["input"]["filters"]["extra_constraint"] = json!(true);
    server
        .post(v1::collections::BROWSE_PREVIEW)
        .add_header("authorization", &auth)
        .json(&lossy)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    let operation = Uuid::now_v7();
    let save = json!({ "schema_version":1, "operation_id":operation, "title":"Saved library", "input":input, "expected_observation":p.observation} );
    let response = server
        .post(v1::collections::BROWSE_CREATE)
        .add_header("authorization", &auth)
        .json(&save)
        .await;
    response.assert_status_ok();
    let response: Value = response.json();
    let ack: CollectionAuthoringReceipt =
        serde_json::from_value(response["data"].clone())?;
    let mut reused_operation = save.clone();
    reused_operation["title"] = json!("Different payload");
    server
        .post(v1::collections::BROWSE_CREATE)
        .add_header("authorization", &auth)
        .json(&reused_operation)
        .await
        .assert_status(StatusCode::CONFLICT);
    let path = format!("/api/v1/collections/{}/authoring", ack.collection_id);
    let state_response =
        server.get(&path).add_header("authorization", &auth).await;
    state_response.assert_status_ok();
    let value: Value = state_response.json();
    let state: CollectionAuthoringState =
        serde_json::from_value(value["data"].clone())?;
    assert_eq!(state.title, "Saved library");
    assert_eq!(state.definition_revision, ack.result_revision);
    assert!(matches!(
        state.definition,
        CollectionAuthoringDefinition::BrowseQuery { .. }
    ));
    server
        .get(&path)
        .add_header("authorization", &foreign)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let read = server
        .get(&format!(
            "/api/v1/collections/{}/authoring-members",
            ack.collection_id
        ))
        .add_header("authorization", &auth)
        .await;
    read.assert_status_ok();
    let value: Value = read.json();
    let snapshot: CollectionEditableSnapshot =
        serde_json::from_value(value["data"].clone())?;
    assert!(snapshot.complete);
    assert_eq!(snapshot.items.len(), 1);
    // A saved Browse query has no manual membership rows. Its directory
    // count must still agree with the complete authorized member snapshot.
    let directory = server
        .get(v1::collections::COLLECTION)
        .add_query_param("include_item_counts", "true")
        .add_header("authorization", &auth)
        .await;
    directory.assert_status_ok();
    let value: Value = directory.json();
    let page: ListCollectionsResponse =
        serde_json::from_value(value["data"].clone())?;
    let summary = page
        .collections
        .iter()
        .find(|s| s.identity.id == ack.collection_id)
        .expect("saved Browse collection in the directory");
    assert_eq!(summary.item_count as usize, snapshot.items.len());
    assert_eq!(
        snapshot.observation.definition_revision,
        ack.result_revision
    );
    assert!(
        !snapshot.items[0]
            .item_key
            .as_str()
            .contains(&media.to_string())
    );
    let update = json!({ "schema_version":1, "operation_id":Uuid::now_v7(), "expected_revision":ack.result_revision, "title":"Edited library", "input":input, "expected_observation":p.observation} );
    server
        .put(&format!("/api/v1/collections/{}/browse", ack.collection_id))
        .add_header("authorization", &auth)
        .json(&update)
        .await
        .assert_status_ok();
    let receipt = server
        .get(&format!(
            "/api/v1/collections/authoring-operations/{operation}"
        ))
        .add_header("authorization", &auth)
        .await;
    receipt.assert_status_ok();
    let value: Value = receipt.json();
    let receipt: CollectionAuthoringReceipt =
        serde_json::from_value(value["data"].clone())?;
    assert_eq!(receipt.result_revision, ack.result_revision);
    assert!(receipt.replayed);
    // Legacy update cannot silently discard the stored Browse query.
    server
        .put(&format!("/api/v1/collections/{}", ack.collection_id))
        .add_header("authorization", &auth)
        .json(&json!({ "title":"Bypass", "expected_revision":ack.result_revision+1} ))
        .await
        .assert_status(StatusCode::CONFLICT);
    let manual = CollectionId::new();
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,kind,source,visibility) VALUES($1,$2,'Staged','user',$3,'manual','manual','private')").bind(manual.0).bind(manual.stable_key()).bind(owner).execute(&pool).await?;
    let members_path =
        format!("/api/v1/collections/{manual}/authoring-members");
    let snapshot_response = server
        .get(&members_path)
        .add_header("authorization", &auth)
        .await;
    snapshot_response.assert_status_ok();
    let value: Value = snapshot_response.json();
    let snapshot: CollectionEditableSnapshot =
        serde_json::from_value(value["data"].clone())?;
    let edit_path = format!("/api/v1/collections/{manual}/edits");
    let staged = SaveCollectionEditsRequest {
        schema_version: 1,
        operation_id: Uuid::now_v7(),
        expected: CollectionEditVersion::Manual {
            definition_revision: snapshot.state.definition_revision,
        },
        expected_observation: snapshot.observation,
        title: Some("Atomic HTTP".into()),
        duplicate_policy: Some(CollectionDuplicatePolicy::RejectDuplicates),
        edits: vec![CollectionEdit::Add {
            client_key: "first".into(),
            media_id: ferrex_core::types::MediaID::Movie(
                ferrex_core::types::MovieID(media),
            ),
            title_override: None,
        }],
        live_order_intent: None,
        order: Some(vec![CollectionEditKey::Added {
            client_key: "first".into(),
        }]),
    };
    server
        .post(&edit_path)
        .json(&staged)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    server
        .post(&edit_path)
        .add_header("authorization", &foreign)
        .json(&staged)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let mut prefix = staged.clone();
    prefix.order = Some(vec![]);
    server
        .post(&edit_path)
        .add_header("authorization", &auth)
        .json(&prefix)
        .await
        .assert_status(StatusCode::CONFLICT);
    let saved = server
        .post(&edit_path)
        .add_header("authorization", &auth)
        .json(&staged)
        .await;
    saved.assert_status_ok();
    let value: Value = saved.json();
    let saved: CollectionAuthoringReceipt =
        serde_json::from_value(value["data"].clone())?;
    assert_eq!(saved.result_revision, 1);
    assert_eq!(saved.outcomes[0].status, "added");
    let replay = server
        .post(&edit_path)
        .add_header("authorization", &auth)
        .json(&staged)
        .await;
    replay.assert_status_ok();
    let value: Value = replay.json();
    assert_eq!(value["data"]["replayed"], true);
    let mut stale = staged.clone();
    stale.operation_id = Uuid::now_v7();
    server
        .post(&edit_path)
        .add_header("authorization", &auth)
        .json(&stale)
        .await
        .assert_status(StatusCode::CONFLICT);
    server.post(&format!("/api/v1/collections/{manual}/items:reorder"))
        .add_header("authorization", &auth)
        .json(&json!({"ordering":[{"item_key":format!("movie:{media}"),"position":5}],"expected_revision":1}))
        .await.assert_status_ok();
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT position_key::bigint FROM collection_manual_memberships WHERE collection_id=$1").bind(manual.0).fetch_one(&pool).await?,5);
    let final_snapshot = server
        .get(&members_path)
        .add_header("authorization", &auth)
        .await;
    final_snapshot.assert_status_ok();
    let value: Value = final_snapshot.json();
    let final_snapshot: CollectionEditableSnapshot =
        serde_json::from_value(value["data"].clone())?;
    assert_eq!(final_snapshot.state.title, "Atomic HTTP");
    assert_eq!(
        final_snapshot.state.duplicate_policy,
        CollectionDuplicatePolicy::RejectDuplicates
    );
    assert_eq!(final_snapshot.items.len(), 1);
    assert_eq!(
        saved.outcomes[0].member_key.as_ref(),
        Some(&final_snapshot.items[0].item_key)
    );
    let enabled =
        std::env::var("FERREX_COLLECTION_AUTHORING_RESOLUTION_WRITERS_DRAINED")
            .is_ok_and(|v| v == "true");
    assert_eq!(cap.terminal_operation_resolution_v1, enabled);
    let resolve_path = |op: Uuid| {
        v1::collections::AUTHORING_RESOLVE
            .replace("{operation_id}", &op.to_string())
    };
    let outcome_path = |op: Uuid| {
        v1::collections::AUTHORING_OUTCOME
            .replace("{operation_id}", &op.to_string())
    };
    let retained = ResolveCollectionAuthoringOperationRequest {
        schema_version: 1,
        expected_server_id: p.observation.authority.server_id,
        operation: OriginalCollectionAuthoringOperation::CreateBrowse {
            request_json: serde_json::to_string(&save)?,
        },
    };
    server
        .get(&outcome_path(operation))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    server
        .post(&resolve_path(operation))
        .json(&retained)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    if !enabled {
        server
            .get(&outcome_path(operation))
            .add_header("authorization", &auth)
            .await
            .assert_status(StatusCode::CONFLICT);
        server
            .post(&resolve_path(operation))
            .add_header("authorization", &auth)
            .json(&retained)
            .await
            .assert_status(StatusCode::CONFLICT);
    } else {
        let r = server
            .post(&resolve_path(operation))
            .add_header("authorization", &auth)
            .json(&retained)
            .await;
        r.assert_status_ok();
        let v: Value = r.json();
        assert_eq!(v["data"]["outcome"]["kind"], "committed");
        assert_eq!(v["data"]["account_id"], json!(owner));
        let absent = server
            .get(&outcome_path(operation))
            .add_header("authorization", &foreign)
            .await;
        absent.assert_status_ok();
        let v: Value = absent.json();
        assert_eq!(v["data"]["outcome"]["kind"], "unresolved");
        let stale_id = Uuid::now_v7();
        let mut stale_save = save.clone();
        stale_save["operation_id"] = json!(stale_id);
        stale_save["expected_observation"]["member_count"] = json!(999);
        let explicit = ResolveCollectionAuthoringOperationRequest {
            schema_version: 1,
            expected_server_id: p.observation.authority.server_id,
            operation: OriginalCollectionAuthoringOperation::CreateBrowse {
                request_json: serde_json::to_string(&stale_save)?,
            },
        };
        let r = server
            .post(&resolve_path(stale_id))
            .add_header("authorization", &auth)
            .json(&explicit)
            .await;
        r.assert_status_ok();
        let v: Value = r.json();
        assert_eq!(v["data"]["outcome"]["kind"], "rejected");
        assert_eq!(
            v["data"]["outcome"]["rejection"]["reason"],
            "collection_query_source_changed"
        );
        let r = server
            .get(&outcome_path(stale_id))
            .add_header("authorization", &auth)
            .await;
        r.assert_status_ok();
        let recovered: Value = r.json();
        assert_eq!(recovered["data"]["outcome"], v["data"]["outcome"]);
        server
            .post(v1::collections::BROWSE_CREATE)
            .add_header("authorization", &auth)
            .json(&stale_save)
            .await
            .assert_status(StatusCode::CONFLICT);
        server
            .get(
                &v1::collections::AUTHORING_OPERATION
                    .replace("{operation_id}", &stale_id.to_string()),
            )
            .add_header("authorization", &auth)
            .await
            .assert_status(StatusCode::NOT_FOUND);
    }
    // Exercise the advertised protocol through the isolated production router.
    // Native UI preparation and running-service activation are separate gates.
    let mut unsupported = staged.clone();
    unsupported.operation_id = Uuid::now_v7();
    unsupported.order = None;
    unsupported.live_order_intent =
        Some(LiveOrderIntent::SurvivorsThenAppendV1 { keys: vec![] });
    server
        .post(&edit_path)
        .add_header("authorization", &auth)
        .json(&unsupported)
        .await
        .assert_status(StatusCode::CONFLICT);
    let live_policy =
        ferrex_core::api::types::live_collections::LiveCollectionPolicy {
            discovery:
                ferrex_core::api::types::semantic_discovery::DiscoveryRequest {
                    pipeline: Default::default(),
                    request_id: Uuid::now_v7(),
                    prompt: "Stored fixture only".into(),
                    library_ids: vec![ferrex_model::LibraryId(library)],
                    filters: Default::default(),
                    reference_media_ids: vec![],
                    pinned_media_ids: vec![],
                    target_count: 3,
                    use_watch_history: false,
                    language: None,
                },
            refresh_interval_minutes: 60,
            automatic: false,
        };
    sqlx::query("INSERT INTO live_collection_heads(collection_id,owner_id,policy_revision,membership_revision,overlay_revision,policy,pinned,excluded,members,generated_members,next_refresh_at) VALUES($1,$2,1,1,1,$3,'[]','[]',$4,$4,now())").bind(manual.0).bind(owner).bind(serde_json::to_value(live_policy)?).bind(json!([ferrex_model::MediaID::Movie(ferrex_model::MovieID(media))])).execute(&pool).await?;
    let author =
        ferrex_core::database::repositories::collections::PostgresCollectionRepository::new(
            pool.clone(),
        );
    let snapshot = author.collection_editable_snapshot(owner, manual).await?;
    let mut intent = SaveCollectionEditsRequest {
        schema_version: 1,
        operation_id: Uuid::now_v7(),
        expected: CollectionEditVersion::Live {
            definition_revision: snapshot.state.definition_revision,
            version: snapshot.observation.live_version.unwrap(),
        },
        expected_observation: snapshot.observation.clone(),
        title: Some("Live intent HTTP".into()),
        duplicate_policy: None,
        edits: vec![CollectionEdit::Add {
            client_key: "existing-pin".into(),
            media_id: ferrex_model::MediaID::Movie(ferrex_model::MovieID(
                media,
            )),
            title_override: None,
        }],
        order: None,
        live_order_intent: Some(LiveOrderIntent::SurvivorsThenAppendV1 {
            keys: vec![CollectionEditKey::Added {
                client_key: "existing-pin".into(),
            }],
        }),
    };
    let response = server
        .post(&edit_path)
        .add_header("authorization", &auth)
        .json(&intent)
        .await;
    response.assert_status_ok();
    let value: Value = response.json();
    let receipt: CollectionAuthoringReceipt =
        serde_json::from_value(value["data"].clone())?;
    let response = server
        .get(&members_path)
        .add_header("authorization", &auth)
        .await;
    response.assert_status_ok();
    let value: Value = response.json();
    let readback: CollectionEditableSnapshot =
        serde_json::from_value(value["data"].clone())?;
    assert!(readback.complete);
    assert_eq!(receipt.operation_id, intent.operation_id);
    assert_eq!(receipt.collection_id, manual);
    assert_eq!(
        receipt.payload_hash,
        ferrex_core::application::lab_selection::canonical_hash(&(
            "collection_edits_v1",
            manual,
            &intent
        ))?
    );
    assert_eq!(readback.state.definition_revision, receipt.result_revision);
    assert_eq!(readback.observation.member_count, receipt.member_count);
    assert_eq!(
        readback.observation.authority,
        snapshot.observation.authority
    );
    assert_eq!(
        readback.observation.ordered_membership_hash,
        receipt.membership_hash
    );
    assert_eq!(readback.observation.live_version, receipt.live_version);
    assert_eq!(readback.state.title, "Live intent HTTP");
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM live_collection_order_versions WHERE collection_id=$1"
        )
        .bind(manual.0)
        .fetch_one(&pool)
        .await?,
        1
    );
    for response in
        [
            server
                .post(&edit_path)
                .add_header("authorization", &auth)
                .json(&intent)
                .await,
            server
                .get(&v1::collections::AUTHORING_OPERATION.replace(
                    "{operation_id}",
                    &intent.operation_id.to_string(),
                ))
                .add_header("authorization", &auth)
                .await,
        ]
    {
        response.assert_status_ok();
        let value: Value = response.json();
        let mut replay: CollectionAuthoringReceipt =
            serde_json::from_value(value["data"].clone())?;
        assert!(replay.replayed);
        replay.replayed = receipt.replayed;
        assert_eq!(
            serde_json::to_value(replay)?,
            serde_json::to_value(&receipt)?
        );
    }
    // Reproduce the older HTTP extraction boundary using its frozen exact DTO.
    // A valid old body reaches the writer; adding intent must fail extraction
    // before even a potentially valid overlay-only mutation can execute.
    let old_router=Router::new().route("/legacy-edits",axum::routing::post(move |axum::extract::State(pool):axum::extract::State<PgPool>,axum::Json(old):axum::Json<PreIntentHttpSaveRequest>| async move {
        let request:SaveCollectionEditsRequest=serde_json::from_value(serde_json::to_value(old).unwrap()).unwrap();
        ferrex_core::database::repositories::collections::PostgresCollectionRepository::new(pool).save_collection_edits(owner,manual,request).await.unwrap();StatusCode::OK
    })).with_state(pool.clone());
    let old_server = TestServer::builder()
        .http_transport()
        .build(old_router.into_make_service())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    intent.operation_id = Uuid::now_v7();
    intent.expected = CollectionEditVersion::Live {
        definition_revision: readback.state.definition_revision,
        version: readback.observation.live_version.unwrap(),
    };
    intent.expected_observation = readback.observation;
    intent.title = None;
    intent.edits = vec![];
    intent.live_order_intent = None;
    old_server
        .post("/legacy-edits")
        .json(&intent)
        .await
        .assert_status_ok();
    let before = author.collection_editable_snapshot(owner, manual).await?;
    intent.operation_id = Uuid::now_v7();
    intent.expected = CollectionEditVersion::Live {
        definition_revision: before.state.definition_revision,
        version: before.observation.live_version.unwrap(),
    };
    intent.expected_observation = before.observation.clone();
    intent.edits = vec![CollectionEdit::ClearOverlay {
        media_id: ferrex_model::MediaID::Movie(ferrex_model::MovieID(media)),
    }];
    intent.live_order_intent = Some(LiveOrderIntent::SurvivorsThenAppendV1 {
        keys: vec![CollectionEditKey::Existing {
            item_key: before.items[0].item_key.clone(),
        }],
    });
    old_server
        .post("/legacy-edits")
        .json(&intent)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        author
            .collection_editable_snapshot(owner, manual)
            .await?
            .observation,
        before.observation
    );
    assert!(
        author
            .collection_authoring_operation(owner, intent.operation_id)
            .await
            .is_err()
    );
    let _: CollectionId = ack.collection_id;
    Ok(())
}

/// Pre-intent request shape from accepted root8138a6d9, including its strict
/// unknown-field rule. This boundary fixture uses the real Axum JSON extractor.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PreIntentHttpSaveRequest {
    schema_version: u16,
    operation_id: Uuid,
    expected: CollectionEditVersion,
    expected_observation: CollectionEditObservation,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    duplicate_policy: Option<CollectionDuplicatePolicy>,
    edits: Vec<CollectionEdit>,
    #[serde(default)]
    order: Option<Vec<CollectionEditKey>>,
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn ordered_music_collection_roundtrip(pool: PgPool) -> Result<()> {
    use OrderedCollectionEdit::{Append, Move, Save};
    use ferrex_core::api::types::catalog::{ItemId, ItemRef, LibraryId};

    let root = tempfile::tempdir()?;
    let app = common::build_test_app_with_media_root(
        pool.clone(),
        &NoopStartupHooks,
        root.path().to_owned(),
    )
    .await?;
    let (router, state, _temp) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (_, token) =
        common::create_test_account(&server, &state, "order_http").await?;
    let auth = format!("Bearer {token}");
    let library = LibraryId::new();
    let item = ItemId::generate();
    let target = CollectionTarget::Catalog {
        target: ItemRef { library, item },
    };
    let folder = root.path().display().to_string();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Records','music',ARRAY[$2])")
        .bind(library.0).bind(&folder).execute(&pool).await?;
    sqlx::query("INSERT INTO catalog_items(library_id,id,kind,family,title) VALUES($1,$2,'music.recording','music','One song')")
        .bind(library.0).bind(item.0).execute(&pool).await?;
    let edition = Uuid::now_v7();
    let rendition = Uuid::now_v7();
    let asset = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO catalog_editions(library_id,item_id,id) VALUES($1,$2,$3)",
    )
    .bind(library.0)
    .bind(item.0)
    .bind(edition)
    .execute(&pool)
    .await?;
    sqlx::query("INSERT INTO catalog_renditions(library_id,edition_id,id,content) VALUES($1,$2,$3,'audio')")
        .bind(library.0).bind(edition).bind(rendition).execute(&pool).await?;
    sqlx::query("INSERT INTO catalog_assets(library_id,id,root_path,relative_path,byte_len,modified_ns,content,duration_ms)
        VALUES($1,$2,$3,'one.flac',400,1000,'audio',42000)")
        .bind(library.0).bind(asset).bind(folder).execute(&pool).await?;
    sqlx::query("INSERT INTO catalog_parts(library_id,rendition_id,id,position,asset_id) VALUES($1,$2,$3,0,$4)")
        .bind(library.0).bind(rendition).bind(Uuid::now_v7()).bind(asset).execute(&pool).await?;

    let created = server
        .post(v1::collections::MANUAL_CREATE_ONCE)
        .add_header("authorization", &auth)
        .json(&json!({
            "request_id": Uuid::now_v7(),
            "collection": {"title":"Encore","presentation":"playlist","duplicate_policy":"keep_all"}
        }))
        .await;
    created.assert_status_ok();
    let created: CreateManualCollectionOnceResponse =
        serde_json::from_value(created.json::<Value>()["data"].clone())?;
    let id = created.collection.summary.identity.id;
    let path = format!("/api/v1/collections/{id}/ordered");
    server
        .get(&path)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let read = async || {
        let page = server.get(&path).add_header("authorization", &auth).await;
        page.assert_status_ok();
        serde_json::from_value::<OrderedCollectionPage>(
            page.json::<Value>()["data"].clone(),
        )
    };
    let write = async |base: &OrderedCollectionPage, edit| {
        let request = EditOrderedCollection {
            operation_id: Uuid::now_v7(),
            expected_revision: base.revision,
            observation: base.observation.clone(),
            edits: vec![edit],
            keep_all: true,
        };
        let reply = server
            .post(&path)
            .add_header("authorization", &auth)
            .json(&request)
            .await;
        reply.assert_status_ok();
        serde_json::from_value::<OrderedCollectionReceipt>(
            reply.json::<Value>()["data"].clone(),
        )
    };
    let empty = read().await?;
    assert!(empty.editable);
    let a = write(&empty, Save { target }).await?.added[0];
    let once = read().await?;
    assert!(write(&once, Save { target }).await?.added.is_empty());
    let again = Append {
        targets: vec![target],
    };
    let b = write(&once, again).await?.added[0];
    assert_ne!(a, b);
    let twice = read().await?;
    assert_eq!(twice.entries[0].id, a);
    assert_eq!(twice.entries[1].id, b);
    let moved = write(
        &twice,
        Move {
            entry: b,
            before: Some(a),
        },
    )
    .await?;
    let reopened = read().await?;
    assert_eq!(reopened.collection_id, id);
    assert!(reopened.access.is_none());
    assert_eq!(
        reopened.entries[0].catalog_kind.as_deref(),
        Some("music.recording")
    );
    assert_eq!(reopened.revision, moved.revision);
    assert_eq!(reopened.total, 2);
    assert_eq!(reopened.entries[0].id, b);
    assert_eq!(reopened.entries[1].id, a);
    assert!(reopened.entries.iter().all(|v| v.target == Some(target)));
    Ok(())
}
