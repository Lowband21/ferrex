//! Mounted HTTP guards prove that guessed identities cannot bypass library authority.
use anyhow::Result;
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use ferrex_core::{
    api::routes::{utils::replace_param, v1},
    infra::cache::ImageFileStore,
};
use ferrex_server::infra::{app_state::AppState, startup::NoopStartupHooks};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use uuid::Uuid;

mod common;

async fn grant_admin(state: &AppState, user: Uuid) -> Result<()> {
    let role = state
        .unit_of_work()
        .rbac
        .get_all_roles()
        .await?
        .into_iter()
        .find(|role| role.name == "admin")
        .unwrap();
    state
        .unit_of_work()
        .rbac
        .assign_user_role(user, role.id, user)
        .await?;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn restricted_account_cannot_read_hidden_libraries_art_watch_or_playback(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _tempdir) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    server.post(v1::auth::REGISTER).json(&json!({"username":"public-registration","password":"Password#123"})).await.assert_status(StatusCode::FORBIDDEN);
    let (owner, owner_token) =
        common::create_test_account(&server, &state, "authority_owner").await?;
    let (account, token) =
        common::create_test_account(&server, &state, "authority_child").await?;
    grant_admin(&state, owner).await?;
    let allowed = Uuid::new_v4();
    let hidden = Uuid::new_v4();
    for (id, name) in [
        (allowed, "Allowed Library"),
        (hidden, "PRIVATE LIBRARY NAME"),
    ] {
        sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'movies',ARRAY[$2])").bind(id).bind(name).execute(&pool).await?;
    }
    let movie = Uuid::new_v4();
    let file = Uuid::new_v4();
    let image = Uuid::new_v4();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie','/private/movie.mkv','private.mkv',100)").bind(file).bind(hidden).bind(movie).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,123,'PRIVATE MOVIE TITLE',1)").bind(movie).bind(hidden).bind(file).execute(&pool).await?;
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'poster','/private.jpg',$2,'movie',100,150,0,0)").bind(image).bind(movie).execute(&pool).await?;
    let integrity = "sha256-hidden-image";
    let blob = ImageFileStore::token_from_integrity(integrity);
    sqlx::query("INSERT INTO cached_images(image_id,image_variant,width,height,size_variant,cache_key,integrity,byte_len) VALUES($1,'poster',100,150,'original','private-art',$2,20)").bind(image).bind(integrity).execute(&pool).await?;
    sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,0,100,1000,1000,1000)").bind(account).bind(movie).execute(&pool).await?;
    let owner_bearer = format!("Bearer {owner_token}");
    let bearer = format!("Bearer {token}");
    let policy_path = format!("/api/v1/admin/users/{account}/content-access");
    server.put(&policy_path).add_header("authorization", owner_bearer.as_str())
        .json(&json!({"expected_revision":1,"all_libraries":false,"library_ids":[allowed]}))
        .await.assert_status_ok();
    let libraries = server
        .get(v1::libraries::COLLECTION)
        .add_header("authorization", bearer.as_str())
        .await;
    libraries.assert_status_ok();
    let libraries: Value = libraries.json();
    assert!(libraries.to_string().contains("Allowed Library"));
    assert!(!libraries.to_string().contains("PRIVATE LIBRARY NAME"));
    for template in [
        v1::libraries::ITEM,
        v1::libraries::MEDIA,
        v1::libraries::movie_batches::COLLECTION,
        v1::libraries::series_bundles::COLLECTION,
        v1::libraries::DISCOVERY,
    ] {
        server
            .get(&replace_param(template, "{id}", &hidden.to_string()))
            .add_header("authorization", bearer.as_str())
            .await
            .assert_status(StatusCode::NOT_FOUND);
    }
    let iid = replace_param(v1::images::IID_ITEM, "{iid}", &image.to_string());
    server
        .get(&iid)
        .add_header("authorization", bearer.as_str())
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let blob_path = replace_param(v1::images::BLOB_ITEM, "{token}", &blob);
    server
        .get(&blob_path)
        .add_header("authorization", bearer.as_str())
        .add_header("if-none-match", format!("\"{blob}\""))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let ticket =
        replace_param(v1::stream::PLAYBACK_TICKET, "{id}", &file.to_string());
    server
        .get(&ticket)
        .add_header("authorization", bearer.as_str())
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let watch = server
        .get(v1::watch::STATE)
        .add_header("authorization", bearer.as_str())
        .await;
    watch.assert_status_ok();
    assert!(
        !watch
            .json::<Value>()
            .to_string()
            .contains(&movie.to_string())
    );
    let snapshot = server
        .get("/api/v1/users/me/content-access")
        .add_header("authorization", bearer.as_str())
        .await;
    snapshot.assert_status_ok();
    assert!(snapshot.json::<Value>().get("first_home_v1").is_none());
    let snapshot = snapshot.json::<Value>()["data"].clone();
    let tagged = server
        .get("/api/v1/users/me/content-access")
        .add_header("authorization", bearer.as_str())
        .add_header("x-ferrex-content-lease", "2")
        .add_header(
            "x-ferrex-verification-nonce",
            "0123456789abcdef0123456789abcdef",
        )
        .add_header("ferrex-first-home-v1", "1")
        .await;
    tagged.assert_status_ok();
    let answer = tagged.json::<Value>();
    let caps = server
        .get(v1::native::CAPABILITIES)
        .add_header("authorization", bearer.as_str())
        .await;
    caps.assert_status_ok();
    let capabilities = caps.json::<Value>();
    assert!(answer["first_home_v1"].is_object());
    assert_eq!(answer["first_home_v1"], capabilities["data"]["home"]);
    assert_eq!(
        answer["data"]["server_id"],
        capabilities["data"]["server_id"]
    );
    assert_eq!(
        answer["data"]["permitted_library_ids"],
        snapshot["permitted_library_ids"]
    );
    server
        .post("/api/v1/users/me/content-access/verify")
        .add_header("authorization", bearer.as_str())
        .json(&snapshot)
        .await
        .assert_json(&json!({"status":"success","data":true}));
    server.put(&policy_path).add_header("authorization", owner_bearer.as_str())
        .json(&json!({"expected_revision":2,"all_libraries":false,"library_ids":[]}))
        .await.assert_status_ok();
    let revoked = server
        .post("/api/v1/users/me/content-access/verify")
        .add_header("authorization", bearer.as_str())
        .json(&snapshot)
        .await;
    revoked.assert_status_ok();
    assert_eq!(revoked.json::<Value>()["data"], false);
    server
        .get(&replace_param(
            v1::libraries::ITEM,
            "{id}",
            &allowed.to_string(),
        ))
        .add_header("authorization", bearer)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn discovery_request_recovery_replays_without_provider_and_is_owner_scoped(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::api::types::semantic_discovery::{
        DiscoveryOperation, DiscoveryRequest,
    };
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _tempdir) = app.into_parts();
    let server = TestServer::builder()
        .http_transport()
        .build(
            router
                .with_state(state.clone())
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "recovery_owner").await?;
    let (_, other_token) =
        common::create_test_account(&server, &state, "recovery_other").await?;
    let corpus = state
        .unit_of_work()
        .content_access
        .resolve_corpus(owner)
        .await?;
    let request = DiscoveryRequest {
        pipeline: Default::default(),
        request_id: Uuid::new_v4(),
        prompt: "Explicit discovery".into(),
        library_ids: vec![],
        filters: Default::default(),
        reference_media_ids: vec![],
        pinned_media_ids: vec![],
        target_count: 8,
        use_watch_history: false,
        language: None,
    };
    let proposal_id = Uuid::new_v4();
    let run_id = Uuid::new_v4();
    sqlx::query("INSERT INTO intelligence_runs(id,run_kind,status,user_id,finished_at) VALUES($1,'recommend','failed',$2,now())").bind(run_id).bind(owner).execute(&pool).await?;
    sqlx::query("INSERT INTO semantic_discovery_runs(id,run_id,owner_id,request_id,policy_revision,corpus_revision,request,status,reserved_tokens,server_id) VALUES($1,$2,$3,$4,$5,$6,$7,'failed',0,$8)")
        .bind(proposal_id).bind(run_id).bind(owner).bind(request.request_id).bind(corpus.policy_revision()).bind(corpus.corpus_revision()).bind(serde_json::to_value(&request)?).bind(corpus.server_id()).execute(&pool).await?;
    let bearer = format!("Bearer {token}");
    let response = server
        .post(v1::discovery::RUNS)
        .add_header("authorization", bearer.as_str())
        .json(&request)
        .await;
    response.assert_status_ok();
    assert_eq!(
        response.json::<Value>()["data"]["proposal_id"],
        proposal_id.to_string()
    );
    let path = v1::discovery::REQUEST
        .replace("{request_id}", &request.request_id.to_string());
    let response = server
        .get(&path)
        .add_header("authorization", bearer.as_str())
        .await;
    response.assert_status_ok();
    let operation: DiscoveryOperation =
        serde_json::from_value(response.json::<Value>()["data"].clone())?;
    assert_eq!(operation.record.run_id, run_id);
    assert!(operation.record.proposal.is_none());
    assert_eq!(operation.rule.prompt, request.prompt);
    let mut changed = request;
    changed.prompt.push('!');
    server
        .post(v1::discovery::RUNS)
        .add_header("authorization", bearer.as_str())
        .json(&changed)
        .await
        .assert_status(StatusCode::CONFLICT);
    server
        .get(&path)
        .add_header("authorization", format!("Bearer {other_token}"))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1").bind(owner).execute(&pool).await?;
    server
        .get(&path)
        .add_header("authorization", bearer.as_str())
        .await
        .assert_status(StatusCode::CONFLICT);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM semantic_discovery_runs WHERE owner_id=$1"
        )
        .bind(owner)
        .fetch_one(&pool)
        .await?,
        1
    );
    Ok(())
}
