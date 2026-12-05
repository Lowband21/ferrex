//! Authenticated feature transport with explicitly composed test-only registrations.
use anyhow::Result;
use axum::{Router, http::StatusCode, middleware, routing::post};
use axum_test::TestServer;
use ferrex_core::{
    api::{
        routes::v1,
        types::{lab::HardFilters, semantic_discovery::*},
    },
    application::discovery_plan_edit::{
        DiscoveryPlanEditRules, accept_preview,
    },
    database::repositories::semantic_discovery::SemanticDiscoveryRepository,
    query::{discovery_logic::*, expression::compile_builder},
};
use ferrex_server::{
    handlers::{semantic_discovery::plan_edit, users::auth},
    infra::startup::NoopStartupHooks,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use uuid::Uuid;
mod common;
const PREVIEW: &str = "/api/v1/discovery/plan-edits/preview";
const COMMIT: &str = "/api/v1/discovery/plan-edits/commit";

async fn audit(pool: &PgPool, owner: Uuid) -> Result<Uuid> {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO intelligence_runs(id,user_id,run_kind,status) VALUES($1,$2,'recommend','queued')")
        .bind(id).bind(owner).execute(pool).await?;
    Ok(id)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn authenticated_preview_errors_and_original_commit_recovery_without_runtime(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let feature = Router::new()
        .route(PREVIEW, post(plan_edit::preview))
        .route(COMMIT, post(plan_edit::commit))
        .layer(axum::extract::DefaultBodyLimit::max(
            PLAN_EDIT_REQUEST_BYTES,
        ))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::middleware::auth_middleware,
        ));
    let router: Router<()> = router.merge(feature).with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "typed-plan-owner")
            .await?;
    let bearer = format!("Bearer {token}");
    let corpus = state
        .unit_of_work()
        .content_access
        .resolve_corpus(owner)
        .await?;
    let repository = SemanticDiscoveryRepository::new(pool.clone());
    let request = DiscoveryRequest {
        request_id: Uuid::new_v4(),
        pipeline: Default::default(),
        prompt: "Available movies".into(),
        library_ids: vec![],
        filters: HardFilters {
            available_only: true,
            ..Default::default()
        },
        reference_media_ids: vec![],
        pinned_media_ids: vec![],
        target_count: 1,
        use_watch_history: false,
        language: None,
    };
    let logic = DiscoveryPlanLogic {
        result_limit: None,
        deterministic_filters: vec![DiscoveryDeterministicFilter {
            id: "movies".into(),
            expression: compile_builder("eq('media_kind','movie')")?,
        }],
        expression: DiscoveryPlanExpression::Filter {
            id: "movies".into(),
        },
        clause_mappings: vec![DiscoveryClauseMapping {
            clause: "movies".into(),
            filter_ids: vec!["movies".into()],
            criterion_ids: vec![],
        }],
        classification_disposition:
            DiscoveryClassificationDisposition::Deterministic,
    };
    let proposal = DiscoveryProposal {
        id: Uuid::new_v4(),
        run_id: audit(&pool, owner).await?,
        owner_id: owner,
        server_id: corpus.server_id(),
        policy_revision: corpus.policy_revision(),
        corpus_revision: corpus.corpus_revision(),
        selection_contract_version: Some(5),
        eligibility: None,
        query_plan: Some(DiscoveryQueryPlan {
            version: 4,
            logic: Some(logic.clone()),
            explicit_filters: request.filters.clone(),
            hard_filters: request.filters.clone(),
            semantic_criteria: vec![],
            assumptions: vec![],
            recognized_clauses: vec![],
            conflicts: vec![],
        }),
        evaluation: None,
        request: request.clone(),
        candidates: vec![],
        reference_context: vec![],
        coverage: Default::default(),
        choices: vec![],
        notices: vec![],
        model: "fixture".into(),
    };
    repository
        .reserve(proposal.id, proposal.run_id, &corpus, &request, false)
        .await?;
    sqlx::query("UPDATE semantic_discovery_runs SET status='succeeded',proposal=$2,finished_at=now() WHERE id=$1")
        .bind(proposal.id).bind(serde_json::to_value(&proposal)?).execute(&pool).await?;
    let operation = repository.operation(&corpus, request.request_id).await?;
    let preview_request = DiscoveryPlanEditPreviewRequest {
        schema_version: 1,
        base_proposal_id: proposal.id,
        base_revision: operation.proposal_revision.unwrap(),
        expected_authority: operation.authority,
        reviewed_media_ids: vec![],
        scope: DiscoveryRefinementScope::Remaining,
        keep_media_ids: vec![],
        exclude_media_ids: vec![],
        draft: DiscoveryPlanEditDraft {
            filters: request.filters.clone(),
            logic,
            semantic_criteria: vec![],
            assumptions: vec![DiscoveryAssumption {
                id: "note".into(),
                interpretation: "Advisory note only".into(),
            }],
        },
    };
    server
        .post(PREVIEW)
        .json(&preview_request)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let before: (i64,i64) = sqlx::query_as("SELECT (SELECT COUNT(*) FROM semantic_discovery_runs),(SELECT COUNT(*) FROM intelligence_runs)")
        .fetch_one(&pool).await?;
    let response = server
        .post(PREVIEW)
        .add_header("authorization", &bearer)
        .json(&preview_request)
        .await;
    response.assert_status_ok();
    let preview: DiscoveryPlanEditPreview =
        serde_json::from_value(response.json::<Value>()["data"].clone())?;
    assert!(preview.preview_revision.is_some() && preview.evaluation_required);
    let after: (i64,i64) = sqlx::query_as("SELECT (SELECT COUNT(*) FROM semantic_discovery_runs),(SELECT COUNT(*) FROM intelligence_runs)")
        .fetch_one(&pool).await?;
    assert_eq!(
        before, after,
        "preview must not reserve an audit or discovery operation"
    );
    let mut bad = serde_json::to_value(&preview_request)?;
    bad["unknown"] = json!(true);
    let rejected = server
        .post(PREVIEW)
        .add_header("authorization", &bearer)
        .json(&bad)
        .await;
    rejected.assert_status(StatusCode::BAD_REQUEST);
    assert_eq!(
        rejected.json::<Value>()["error"]["code"],
        "malformed_request"
    );
    let mut unsupported = preview_request.clone();
    unsupported.schema_version = 99;
    server
        .post(PREVIEW)
        .add_header("authorization", &bearer)
        .json(&unsupported)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    server
        .post(PREVIEW)
        .add_header("authorization", &bearer)
        .json(&json!({"padding":"x".repeat(PLAN_EDIT_REQUEST_BYTES)}))
        .await
        .assert_status(StatusCode::PAYLOAD_TOO_LARGE);
    let (_, foreign_token) =
        common::create_test_account(&server, &state, "typed-plan-foreign")
            .await?;
    server
        .post(PREVIEW)
        .add_header("authorization", format!("Bearer {foreign_token}"))
        .json(&preview_request)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let caps = server
        .get(v1::discovery::PIPELINE_CAPABILITIES)
        .add_header("authorization", &bearer)
        .await;
    caps.assert_status_ok();
    assert!(
        !caps.json::<Value>()["data"]["plan_edit_v1"]
            .as_bool()
            .unwrap_or(false)
    );
    let command = DiscoveryPlanEditCommitRequest {
        schema_version: 1,
        request_id: Uuid::new_v4(),
        preview_revision: preview.preview_revision.clone().unwrap(),
        preview_request,
    };
    server
        .post(COMMIT)
        .add_header("authorization", &bearer)
        .json(&command)
        .await
        .assert_status(StatusCode::SERVICE_UNAVAILABLE);
    let accepted = accept_preview(command.clone(), preview)?;
    let child_id = Uuid::new_v4();
    let child_run = audit(&pool, owner).await?;
    repository
        .reserve_plan_edit_operation(
            child_id,
            child_run,
            &corpus,
            &accepted.effective_request()?,
            &accepted,
        )
        .await?;
    // Lost acknowledgement: recovery must work with runtime absent and changed authority.
    sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1").bind(owner).execute(&pool).await?;
    let replay = server
        .post(COMMIT)
        .add_header("authorization", &bearer)
        .json(&command)
        .await;
    replay.assert_status_ok();
    assert_eq!(
        replay.json::<Value>()["data"]["proposal_id"],
        child_id.to_string()
    );
    assert_eq!(
        replay.json::<Value>()["data"]["run_id"],
        child_run.to_string()
    );
    let mut changed = command;
    changed.preview_revision.push('x');
    let refused = server
        .post(COMMIT)
        .add_header("authorization", &bearer)
        .json(&changed)
        .await;
    refused.assert_status(StatusCode::CONFLICT);
    assert_eq!(refused.json::<Value>()["error"]["code"], "request_conflict");
    Ok(())
}
