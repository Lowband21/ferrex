//! Real authenticated channel endpoints with a deterministic discovery port.
use super::*;
use ferrex_core::{
    api::types::channels::builder::*,
    application::intelligence_runtime::{
        IntelligenceRunManager,
        semantic_discovery::pipeline::DiscoveryPipelineProvider,
    },
    infra::intelligence::{
        DiscoveryChatTurnRequest, DiscoveryChatTurnResponse,
        DiscoveryClassificationRequest, DiscoveryClassificationResponse,
        DiscoveryResearchRequest, DiscoveryResearchResponse,
    },
};
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::Notify;

#[derive(Default)]
struct Planner {
    calls: AtomicUsize,
    started: Notify,
    release: Notify,
}

#[async_trait]
impl DiscoveryPipelineProvider for Planner {
    async fn chat(
        &self,
        request: DiscoveryChatTurnRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert_eq!(options.max_retries, Some(0));
        assert!(request.tools.is_empty());
        let packet: Value = serde_json::from_str(
            request.messages[1]["content"].as_str().unwrap(),
        )
        .unwrap();
        let step = match packet["idea"].as_str().unwrap() {
            "hold" => {
                self.started.notify_one();
                self.release.notified().await;
                json!({"kind":"question","question":"How long should it run?","choices":["One night","Keep playing"]})
            }
            "invalid" => {
                json!({"kind":"play","reason":"private model diagnostic"})
            }
            _ => json!({
                "kind":"lineup","title":"Shorts","max_entries":3,
                "collection":{"kind":"build_collection","title":"Comedies","prompt":"Three short comedies"}
            }),
        };
        Ok(DiscoveryChatTurnResponse {
            content: Some(json!({"step":step}).to_string()),
            message: Value::Null,
            tool_calls: vec![],
            model_snapshot: String::new(),
            response_model: String::new(),
            provider: String::new(),
            usage: Value::Null,
        })
    }
    async fn classify(
        &self,
        _: DiscoveryClassificationRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        panic!("unexpected classification")
    }
    async fn research(
        &self,
        _: DiscoveryResearchRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
        panic!("unexpected research")
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn channel_builder_is_authenticated_bounded_and_scoped(
    pool: PgPool,
) -> Result<()> {
    let mut app = build_test_app_with_hooks(pool, &NoopStartupHooks).await?;
    let planner = Arc::new(Planner::default());
    let uow = app.state.unit_of_work();
    let runtime = IntelligenceRunManager::from_repositories(
        IntelligenceRunManagerConfig {
            provider_name: "qwen4".into(),
            ..enabled_runtime_config()
        },
        uow.intelligence.clone(),
        uow.query.clone(),
        Arc::new(RouteFakeProvider::default()),
    )
    .with_discovery_pipeline_provider(planner.clone());
    app.state = app.state.with_discovery_runtime(Some(Arc::new(runtime)));
    let (server, state, _tempdir) = server_from_app(app)?;
    let (_, owner) =
        create_test_account(&server, &state, "channel_ideas").await?;
    let (_, other) =
        create_test_account(&server, &state, "other_channel_ideas").await?;
    let endpoint = routes::v1::channels::BUILD;
    let idea =
        |prompt: &str| json!({"request_id":Uuid::new_v4(),"prompt":prompt});
    let post = |token: &str, packet: Value| {
        server
            .post(endpoint)
            .add_header("Authorization", bearer(token))
            .json(&packet)
    };

    server
        .post(endpoint)
        .json(&idea("unauthenticated"))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let caps: Value = server
        .get("/api/v1/channels/capabilities")
        .add_header("Authorization", bearer(&owner))
        .await
        .json();
    assert_eq!(caps["data"]["builder_version"], CHANNEL_BUILDER_VERSION);
    post(&owner, idea("   "))
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    post(&owner, idea(&"x".repeat(MAX_PROMPT_BYTES + 1)))
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    let mut unexpected = idea("movies");
    unexpected["user_id"] = json!(Uuid::new_v4());
    post(&owner, unexpected)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(planner.calls.load(Ordering::SeqCst), 0);

    let first = idea("hold");
    let (held, ()) =
        tokio::join!(async { post(&owner, first.clone()).await }, async {
            tokio::time::timeout(
                Duration::from_secs(5),
                planner.started.notified(),
            )
            .await
            .unwrap();
            post(&owner, idea("duplicate"))
                .await
                .assert_status(StatusCode::TOO_MANY_REQUESTS);
            let answer = post(&other, idea("movies")).await;
            answer.assert_status_ok();
            let parsed: ChannelBuildResponse =
                serde_json::from_value(answer.json::<Value>()["data"].clone())
                    .unwrap();
            assert!(matches!(
                parsed.suggestion,
                ChannelSuggestion::Lineup { max_entries: 3, .. }
            ));
            planner.release.notify_one();
        });
    held.assert_status_ok();
    assert_eq!(
        held.json::<Value>()["data"]["request_id"],
        first["request_id"]
    );
    let rejected = post(&owner, idea("invalid")).await;
    rejected.assert_status(StatusCode::BAD_GATEWAY);
    assert!(!rejected.text().contains("private model diagnostic"));
    assert_eq!(planner.calls.load(Ordering::SeqCst), 3);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn channel_builder_stays_off_without_discovery(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _tempdir) = build_server(pool).await?;
    let (_, owner) =
        create_test_account(&server, &state, "channel_manual").await?;
    let caps: Value = server
        .get("/api/v1/channels/capabilities")
        .add_header("Authorization", bearer(&owner))
        .await
        .json();
    assert!(caps["data"].get("builder_version").is_none());
    server
        .post(routes::v1::channels::BUILD)
        .add_header("Authorization", bearer(&owner))
        .json(&json!({"request_id":Uuid::new_v4(),"prompt":"movie night"}))
        .await
        .assert_status(StatusCode::SERVICE_UNAVAILABLE);
    Ok(())
}
