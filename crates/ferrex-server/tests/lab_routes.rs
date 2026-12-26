//! Isolated HTTP evidence for frozen selection, real auth, and fake inference.
use anyhow::{Context, Result};
use async_trait::async_trait;
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use ferrex_core::{
    api::types::{intelligence::*, lab::*},
    application::intelligence_runtime::IntelligenceRunManagerConfig,
    domain::intelligence::*,
};
use ferrex_server::infra::{app_state::AppState, startup::NoopStartupHooks};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    collections::VecDeque,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use uuid::Uuid;
mod common;

#[derive(Debug, Default)]
struct ChoiceProvider {
    choices: Mutex<VecDeque<Value>>,
    calls: AtomicUsize,
    delay: Mutex<Duration>,
    schemas: Mutex<Vec<Value>>,
}
#[async_trait]
impl IntelligenceModelProvider for ChoiceProvider {
    async fn discover_models(
        &self,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<Vec<IntelligenceModelStatus>> {
        Ok(vec![])
    }
    async fn status(
        &self,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<IntelligenceProviderStatus> {
        Err(IntelligenceProviderError::InvalidRequest {
            message: "status is not part of Lab selection".into(),
        })
    }
    async fn complete_action(
        &self,
        _: IntelligenceActionCompletionRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<IntelligenceActionCompletion> {
        Err(IntelligenceProviderError::InvalidRequest {
            message: "no research tools for frozen candidates".into(),
        })
    }
    async fn complete_chat(
        &self,
        request: IntelligenceChatCompletionRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<IntelligenceChatCompletion> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.schemas
            .lock()
            .unwrap()
            .push(serde_json::to_value(&request.response_schema).unwrap());
        let delay = *self.delay.lock().unwrap();
        tokio::time::sleep(delay).await;
        let content =
            self.choices.lock().unwrap().pop_front().ok_or_else(|| {
                IntelligenceProviderError::InvalidRequest {
                    message: "fake choice queue exhausted".into(),
                }
            })?;
        Ok(IntelligenceChatCompletion {
            model: "fake-lab".into(),
            content,
            attempts: 1,
            usage: Default::default(),
        })
    }
}
fn config() -> IntelligenceRunManagerConfig {
    IntelligenceRunManagerConfig {
        enabled: true,
        provider_name: "fake-lab".into(),
        default_model: Some("fake-lab".into()),
        model_timeout: Duration::from_secs(2),
        tool_timeout: Duration::from_secs(2),
        total_timeout: Duration::from_secs(5),
        max_steps: 4,
        max_tool_calls: 4,
        per_user_concurrency: 1,
        max_malformed_retries: 0,
        max_output_bytes: 64 * 1024,
        max_tool_result_bytes: 64 * 1024,
    }
}
fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}
async fn register(
    server: &TestServer,
    state: &ferrex_server::infra::app_state::AppState,
    name: &str,
) -> Result<(Uuid, String)> {
    common::create_test_account(server, state, name).await
}

/// The Lab handoff uses the public channel preview/save/readback path. Reads
/// and authoring must preserve inactive mode and a paused, ticketless session.
async fn save_proposal_as_channel(
    server: &TestServer,
    token: &str,
    other_token: &str,
    library: Uuid,
    proposal: &Proposal,
) -> Result<()> {
    let capabilities = server
        .get("/api/v1/channels/capabilities")
        .add_header("authorization", bearer(token))
        .await;
    capabilities.assert_status_ok();
    assert_eq!(
        capabilities.json::<Value>()["data"]["proposal_authoring"],
        true
    );
    let request = json!({"title":"Lab integration channel", "library_id":library,
        "source":{"kind":"proposal","proposal_id":proposal.id},"policy":proposal.policy});
    server
        .post("/api/v1/channels/preview")
        .add_header("authorization", bearer(other_token))
        .json(&request)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let mut forged = request.clone();
    forged["policy"]["max_entries"] = json!(1);
    server
        .post("/api/v1/channels/preview")
        .add_header("authorization", bearer(token))
        .json(&forged)
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    forged = request.clone();
    forged["library_id"] = json!(Uuid::new_v4());
    server
        .post("/api/v1/channels/preview")
        .add_header("authorization", bearer(token))
        .json(&forged)
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    forged = request.clone();
    forged["additional_library_ids"] = json!([Uuid::new_v4()]);
    server
        .post("/api/v1/channels/preview")
        .add_header("authorization", bearer(token))
        .json(&forged)
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    let response = server
        .post("/api/v1/channels/preview")
        .add_header("authorization", bearer(token))
        .json(&request)
        .await;
    response.assert_status_ok();
    let preview: Value = response.json::<Value>()["data"].clone();
    let expected: Vec<_> = proposal
        .items
        .iter()
        .map(|item| json!(item.media.media_id))
        .collect();
    let entries = preview["entries"].as_array().context("preview entries")?;
    assert_eq!(
        entries
            .iter()
            .map(|e| e["media_id"].clone())
            .collect::<Vec<_>>(),
        expected
    );
    for item in &proposal.items {
        if proposal.locked_refs.contains(&item.reference) {
            assert!(
                entries
                    .iter()
                    .any(|e| e["media_id"] == json!(item.media.media_id)
                        && e["locked"] == true)
            );
        }
    }
    let provenance = &preview["authoring_provenance"];
    assert_eq!(provenance["proposal_id"], json!(proposal.id));
    assert_eq!(provenance["selection_hash"], proposal.selection_hash);
    assert_eq!(provenance["candidate_hash"], proposal.candidate_hash);
    assert_eq!(provenance["snapshot_hash"], proposal.snapshot_hash);
    let save =
        json!({"preview_id":preview["preview_id"],"command_id":Uuid::new_v4()});
    let response = server
        .post("/api/v1/channels")
        .add_header("authorization", bearer(token))
        .json(&save)
        .await;
    response.assert_status_ok();
    let saved = response.json::<Value>()["data"].clone();
    assert_eq!(saved["preview"], preview);
    // A reader is told in addition who may see the channel.
    let mut channel = saved.clone();
    channel["access"] = json!({"visibility": "private", "is_owner": true, "channel_progress": "individual"});
    let id = saved["id"].as_str().context("saved channel id")?;
    let response = server
        .get(&format!("/api/v1/channels/{id}"))
        .add_header("authorization", bearer(token))
        .await;
    response.assert_status_ok();
    assert_eq!(response.json::<Value>()["data"], channel);
    let response = server
        .get(&format!("/api/v1/channels/{id}/session"))
        .add_header("authorization", bearer(token))
        .await;
    response.assert_status_ok();
    let session = response.json::<Value>()["data"].clone();
    assert_eq!(session["status"], "paused");
    assert!(session["ticket"].is_null());
    assert_eq!(session["position_ms"], 0);
    let response = server
        .get("/api/v1/channel-mode")
        .add_header("authorization", bearer(token))
        .await;
    response.assert_status_ok();
    assert!(
        response.json::<Value>()["data"]["mode"]["active_channel_id"].is_null()
    );
    let response = server
        .get("/api/v1/channels")
        .add_header("authorization", bearer(token))
        .await;
    response.assert_status_ok();
    assert!(
        response.json::<Value>()["data"]
            .as_array()
            .unwrap()
            .contains(&channel)
    );
    server
        .get(&format!("/api/v1/channels/{id}"))
        .add_header("authorization", bearer(other_token))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    Ok(())
}
async fn promote(state: &AppState, user: Uuid) -> Result<()> {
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
async fn seed(pool: &PgPool) -> Result<Uuid> {
    let library = Uuid::from_u128(0xabc);
    sqlx::query("INSERT INTO libraries (id,name,library_type,paths) VALUES ($1,'Lab generated fixture','movies',ARRAY['/fixture'])").bind(library).execute(pool).await?;
    for i in 1..=4_u128 {
        let movie = Uuid::from_u128(0x100 + i);
        let file = Uuid::from_u128(0x200 + i);
        sqlx::query("INSERT INTO media_files (id,library_id,media_id,media_type,file_path,filename,file_size) VALUES ($1,$2,$3,'movie',$4,'fixture.mkv',1)").bind(file).bind(library).bind(movie).bind(format!("/fixture/{i}.mkv")).execute(pool).await?;
        sqlx::query("INSERT INTO movie_references (id,library_id,file_id,tmdb_id,title,batch_id) VALUES ($1,$2,$3,$4,$5,1)").bind(movie).bind(library).bind(file).bind(i as i64).bind(format!("Fixture title {i}")).execute(pool).await?;
        sqlx::query("INSERT INTO movie_genres (movie_id,library_id,batch_id,genre_id,name) VALUES ($1,$2,1,18,'Drama')").bind(movie).bind(library).execute(pool).await?;
    }
    Ok(library)
}
async fn post_proposal(
    server: &TestServer,
    token: &str,
    recipe: &Recipe,
    c: &CandidateCheckpoint,
    mode: ProposalMode,
) -> Proposal {
    let response = server
        .post("/api/v1/channel-proposals")
        .add_header("authorization", bearer(token))
        .json(&ProposalCreateRequest {
            recipe_id: recipe.id,
            candidate_id: c.id,
            mode,
            locked_refs: vec![],
            excluded_refs: vec![],
        })
        .await;
    response.assert_status_ok();
    let body: Value = response.json();
    serde_json::from_value(body["data"].clone()).unwrap()
}
async fn terminal(server: &TestServer, token: &str, id: Uuid) -> Proposal {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let response = server
                .get(&format!("/api/v1/channel-proposals/{id}"))
                .add_header("authorization", bearer(token))
                .await;
            response.assert_status_ok();
            let body: Value = response.json();
            let p: Proposal =
                serde_json::from_value(body["data"].clone()).unwrap();
            if !matches!(
                p.status,
                ProposalStatus::Queued | ProposalStatus::Running
            ) {
                return p;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("bounded terminal proposal")
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn lab_frozen_http_journey_uses_genuine_choices_and_scoped_artifacts(
    pool: PgPool,
) -> Result<()> {
    let library = seed(&pool).await?;
    let provider = Arc::new(ChoiceProvider::default());
    let app = common::build_test_app_with_hooks_and_intelligence_provider(
        pool.clone(),
        &NoopStartupHooks,
        config(),
        provider.clone(),
    )
    .await?;
    let (router, state, _tempdir) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, token) = register(&server, &state, "lab_owner").await?;
    let (other, other_token) = register(&server, &state, "lab_other").await?;
    server
        .get("/api/v1/lab/capabilities")
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    server
        .post("/api/v1/lab/snapshots")
        .add_header("authorization", bearer(&other_token))
        .json(&json!({"library_id":library,"title":"Unauthorized capture"}))
        .await
        .assert_status(StatusCode::FORBIDDEN);
    promote(&state, owner).await?;
    let response = server
        .post("/api/v1/lab/snapshots")
        .add_header("authorization", bearer(&token))
        .json(&json!({"library_id":library,"title":"Generated fixture"}))
        .await;
    response.assert_status_ok();
    let body: Value = response.json();
    let snapshot: Snapshot = serde_json::from_value(body["data"].clone())?;
    assert_eq!(snapshot.rows.len(), 4);
    assert_eq!(snapshot.rows[0].title, "Fixture title 1");
    assert!(!serde_json::to_string(&snapshot)?.contains("/fixture/"));
    promote(&state, other).await?;
    server
        .get(&format!("/api/v1/lab/snapshots/{}", snapshot.id))
        .add_header("authorization", bearer(&other_token))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let response=server.post("/api/v1/channel-recipes").add_header("authorization",bearer(&token)).json(&json!({"snapshot_id":snapshot.id,"title":"Two dramas","intent":"A short thoughtful sequence","filters":{"genres_any":["Drama"]},"target_count":2,"alternate_count":1,"exact_movie_count":2})).await;
    response.assert_status_ok();
    let body: Value = response.json();
    let recipe: Recipe = serde_json::from_value(body["data"].clone())?;
    let response = server
        .post("/api/v1/lab/candidates")
        .add_header("authorization", bearer(&token))
        .json(&json!({"recipe_id":recipe.id}))
        .await;
    response.assert_status_ok();
    let body: Value = response.json();
    let candidates: CandidateCheckpoint =
        serde_json::from_value(body["data"].clone())?;
    let deterministic = post_proposal(
        &server,
        &token,
        &recipe,
        &candidates,
        ProposalMode::Deterministic,
    )
    .await;
    // Browser comparison requests explicit numeric pagination parameters.
    let feedback = server
        .get(&format!(
            "/api/v1/channel-feedback?proposal_id={}&limit=100&offset=0",
            deterministic.id
        ))
        .add_header("authorization", bearer(&token))
        .await;
    feedback.assert_status_ok();
    assert_eq!(feedback.json::<Value>()["data"], json!([]));
    assert_eq!(deterministic.status, ProposalStatus::Succeeded);
    assert!(deterministic.run_id.is_none());
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    let response = server.post(&format!("/api/v1/channel-proposals/{}/fork", deterministic.id))
        .add_header("authorization", bearer(&token))
        .json(&json!({"expected_parent_hash":deterministic.selection_hash,"mode":"deterministic","locked_refs":["C1.2"],"excluded_refs":["C1.1"]})).await;
    response.assert_status_ok();
    let body: Value = response.json();
    let locked: Proposal = serde_json::from_value(body["data"].clone())?;
    assert_eq!(locked.parent_id, Some(deterministic.id));
    assert!(locked.items.iter().any(|item| item.reference == "C1.2"));
    assert!(!locked.items.iter().any(|item| item.reference == "C1.1"));
    save_proposal_as_channel(&server, &token, &other_token, library, &locked)
        .await?;
    server.post(&format!("/api/v1/channel-proposals/{}/fork",locked.id))
        .add_header("authorization",bearer(&token))
        .json(&json!({"expected_parent_hash":locked.selection_hash,"mode":"manual","locked_refs":["C1.2"],"excluded_refs":[],"items":["C1.3","C1.4"]})).await.assert_status(StatusCode::BAD_REQUEST);
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    for (wire, expected) in [
        (
            json!({"items":["R1.3","R1.1"],"alternates":["R1.4"]}),
            vec!["C1.3", "C1.1"],
        ),
        (
            json!({"items":["R1.2","R1.4"],"alternates":["R1.1"]}),
            vec!["C1.2", "C1.4"],
        ),
    ] {
        provider.choices.lock().unwrap().push_back(wire);
        let queued = post_proposal(
            &server,
            &token,
            &recipe,
            &candidates,
            ProposalMode::ModelChoice,
        )
        .await;
        let p = terminal(&server, &token, queued.id).await;
        assert_eq!(p.status, ProposalStatus::Succeeded);
        assert!(p.run_id.is_some());
        assert_eq!(
            p.items
                .iter()
                .map(|r| r.reference.as_str())
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(p.candidate_hash, candidates.content_hash);
        save_proposal_as_channel(&server, &token, &other_token, library, &p)
            .await?;
    }
    assert_eq!(provider.calls.load(Ordering::SeqCst), 2);
    let schema = provider.schemas.lock().unwrap()[0].clone();
    let serialized = serde_json::to_string(&schema)?;
    assert!(serialized.contains("R1.4"));
    assert!(!serialized.contains("prefixItems"));
    assert!(!serialized.contains("\"const\""));
    provider
        .choices
        .lock()
        .unwrap()
        .push_back(json!({"items":["FORGED","R1.1"],"alternates":["R1.4"]}));
    let forged = post_proposal(
        &server,
        &token,
        &recipe,
        &candidates,
        ProposalMode::ModelChoice,
    )
    .await;
    assert_eq!(
        terminal(&server, &token, forged.id).await.status,
        ProposalStatus::Failed
    );
    server
        .get(&format!("/api/v1/channel-proposals/{}", deterministic.id))
        .add_header("authorization", bearer(&other_token))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server
        .post(&format!(
            "/api/v1/channel-proposals/{}/cancel",
            deterministic.id
        ))
        .add_header("authorization", bearer(&other_token))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server.post(&format!("/api/v1/channel-proposals/{}/fork",deterministic.id)).add_header("authorization",bearer(&other_token)).json(&json!({"expected_parent_hash":deterministic.selection_hash,"mode":"deterministic","locked_refs":[],"excluded_refs":[]})).await.assert_status(StatusCode::NOT_FOUND);
    *provider.delay.lock().unwrap() = Duration::from_secs(1);
    provider
        .choices
        .lock()
        .unwrap()
        .push_back(json!({"items":["R1.1","R1.2"],"alternates":["R1.3"]}));
    let cancel = post_proposal(
        &server,
        &token,
        &recipe,
        &candidates,
        ProposalMode::ModelChoice,
    )
    .await;
    let response = server
        .post(&format!("/api/v1/channel-proposals/{}/cancel", cancel.id))
        .add_header("authorization", bearer(&token))
        .await;
    response.assert_status_ok();
    assert_eq!(
        terminal(&server, &token, cancel.id).await.status,
        ProposalStatus::Cancelled
    );
    server
        .post(&format!("/api/v1/channel-proposals/{}/cancel", cancel.id))
        .add_header("authorization", bearer(&token))
        .await
        .assert_status_ok();
    let before = snapshot.content_hash.clone();
    sqlx::query("UPDATE movie_references SET title='Changed live metadata' WHERE library_id=$1").bind(library).execute(&pool).await?;
    let response = server
        .get(&format!("/api/v1/lab/snapshots/{}", snapshot.id))
        .add_header("authorization", bearer(&token))
        .await;
    response.assert_status_ok();
    let body: Value = response.json();
    assert_eq!(body["data"]["content_hash"], before);
    assert_eq!(body["data"]["rows"][0]["title"], "Fixture title 1");
    Ok(())
}

/// Opt-in disposable browser fixture. This never connects to a model service.
/// Run only with LAB_BROWSER_READY_FILE inside an explicitly isolated test DB.
/// The ready file contains the local URL only; create `<ready-file>.stop` to end.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "interactive browser fixture requires an explicitly isolated database"]
async fn lab_browser_fixture(pool: PgPool) -> Result<()> {
    let ready = std::env::var("LAB_BROWSER_READY_FILE")
        .map_err(|_| anyhow::anyhow!("LAB_BROWSER_READY_FILE is required"))?;
    let stop = format!("{ready}.stop");
    seed(&pool).await?;
    let provider = Arc::new(ChoiceProvider::default());
    // The browser uses target_count=2 and alternate_count=1 on four fixture rows.
    for _ in 0..20 {
        provider
            .choices
            .lock()
            .unwrap()
            .push_back(json!({"items":["R1.3","R1.1"],"alternates":["R1.4"]}));
    }
    let app = common::build_test_app_with_hooks_and_intelligence_provider(
        pool,
        &NoopStartupHooks,
        config(),
        provider,
    )
    .await?;
    let (router, state, _tempdir) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    // Synthetic fixture account; the password is the literal test-only value
    // from register(): Password#123. No user credential is read or written.
    let (owner, _) = register(&server, &state, "lab_browser_fixture").await?;
    promote(&state, owner).await?;
    let url = server.server_address().expect("HTTP transport address");
    std::fs::write(&ready, url.join("lab")?.as_str())?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15 * 60);
    while tokio::time::Instant::now() < deadline
        && !std::path::Path::new(&stop).exists()
    {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    Ok(())
}
