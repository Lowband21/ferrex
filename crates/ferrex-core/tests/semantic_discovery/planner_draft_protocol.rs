//! Editable planning crosses the actual manager, accounting and authority fences.
#[path = "planner_draft_large_authoring.rs"]
mod large_authoring;

use super::*;
use ferrex_core::domain::intelligence::IntelligencePlanningDraftRejectionReason;

#[derive(Clone, Copy)]
enum BadEdit {
    InvalidJson,
    Stale,
    Immutable,
}
#[derive(Clone, Copy)]
enum MixedBatch {
    TwoEdits,
    EditAndSubmit,
    ReadAndEdit,
}
#[derive(Clone, Copy)]
enum DraftMode {
    Construct,
    Repair,
    Exhausted,
    BadEdit(BadEdit),
    Mixed(MixedBatch),
    Revoked,
    Cancelled,
    TransportRejected(IntelligencePlanningDraftRejectionReason, bool),
}

struct DraftProvider {
    mode: DraftMode,
    pool: PgPool,
    owner: Uuid,
    planning: AtomicUsize,
    requests: Mutex<Vec<DiscoveryChatTurnRequest>>,
    expected_draft: Mutex<Option<Value>>,
    selection: Arc<ScriptedProvider>,
    dispatched: Notify,
}

fn read(id: &str, include_schema: bool) -> DiscoveryToolCall {
    tool(id, "read_plan", json!({"include_schema":include_schema}))
}
fn edit(id: &str, revision: u64, edits: Value) -> DiscoveryToolCall {
    tool(id, "edit_plan", json!({"revision":revision,"edits":edits}))
}
fn submit(id: &str, revision: u64) -> DiscoveryToolCall {
    tool(id, "submit_plan", json!({"revision":revision}))
}
fn set(path: &str, value: Value) -> Value {
    json!({"path":path,"json":value.to_string()})
}
fn report(req: &DiscoveryChatTurnRequest, id: &str) -> Value {
    let message = req
        .messages
        .iter()
        .rev()
        .find(|m| m["role"] == "tool" && m["tool_call_id"] == id)
        .unwrap_or_else(|| panic!("No result for draft tool {id}"));
    serde_json::from_str(message["content"].as_str().unwrap()).unwrap()
}
fn assert_edit(
    req: &DiscoveryChatTurnRequest,
    id: &str,
    revision: u64,
    n: u64,
) {
    let result = report(req, id);
    assert_eq!(result["validated"], true);
    assert_eq!(result["revision"], revision);
    assert_eq!(result["applied_edits"], n);
}
fn assert_rejected(req: &DiscoveryChatTurnRequest, id: &str) {
    let result = report(req, id);
    assert_eq!(result["accepted"], false);
    assert_eq!(result["validated"], false);
    assert_eq!(result["revision"], 1);
    assert_eq!(result["repair_available"], true);
    let validation = &result["validation"];
    assert_eq!(validation["reason"], "plan_schema");
    let schema = &validation["schema"];
    let issues = schema["issues"].as_array().unwrap();
    assert!(!issues.is_empty() && issues.len() <= 8);
    let issue = issues
        .iter()
        .find(|issue| {
            issue["instance_path"] == "/semantic_criteria/0/required_fields/0"
        })
        .expect(
            "A schema rejection must point to the actual invalid draft leaf",
        );
    assert_eq!(issue["schema_path"], "/$defs/required_field/enum");
    assert_eq!(issue["keyword"], "enum");
    assert!(
        issue["allowed_values"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "description")
    );
    assert_eq!(
        issue["allowed_values"],
        ferrex_core::query::discovery_logic::query_plan_json_schema()["$defs"]
            ["required_field"]["enum"],
        "Allowed repair values must come from the exact canonical schema"
    );
    assert_eq!(schema["inspect_tool"], "read_plan");
    assert_eq!(schema["inspect_arguments"], json!({"include_schema":true}));
    assert!(schema["more_issues_possible"].is_boolean());
    assert!(
        !serde_json::to_string(schema)
            .unwrap()
            .contains("unsupported-model-field")
    );
}

impl DraftProvider {
    fn initial(&self, req: &DiscoveryChatTurnRequest) -> Value {
        let result = report(req, "initial");
        assert_eq!(result["revision"], 0);
        assert_eq!(result["draft"]["version"], 4);
        assert!(result["schema"].is_object());
        assert_eq!(
            result["schema"],
            ferrex_core::query::discovery_logic::query_plan_json_schema(),
            "Schema inspection must use the same canonical schema as submission"
        );
        let immutable = result["immutable_paths"].as_array().unwrap();
        for path in [
            "/version",
            "/explicit_filters",
            "/hard_filters",
            "/recognized_clauses",
        ] {
            assert!(immutable.iter().any(|v| v == path));
        }
        if matches!(self.mode, DraftMode::Construct) {
            for (id, path) in [
                ("filters", "/hard_filters"),
                ("criteria", "/semantic_criteria"),
                ("logic", "/logic"),
            ] {
                let section = report(req, id);
                assert_eq!(section["revision"], 0);
                assert_eq!(
                    section["sections"],
                    json!([{"path":path,"value":result["draft"].pointer(path).unwrap(),"exists":true}])
                );
            }
        }
        result["draft"].clone()
    }
    fn sections(&self, req: &DiscoveryChatTurnRequest) -> (Value, Value) {
        let desired = ProtocolProvider::draft(req, true, true);
        let mut criteria = desired["semantic_criteria"].clone();
        if matches!(self.mode, DraftMode::Repair | DraftMode::Exhausted) {
            criteria[0]["required_fields"] = json!(["unsupported-model-field"]);
            criteria[0]["question"] = json!(
                "Does evidence support serious acting? private-draft-schema-marker"
            );
        }
        (criteria, desired["logic"].clone())
    }
    fn assert_retained(&self, req: &DiscoveryChatTurnRequest) {
        let result = report(req, "retained");
        assert_eq!(result["revision"], 1);
        assert_eq!(
            result["draft"],
            self.expected_draft
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .clone(),
            "Failed submission or invalid edits must not replace, partially apply, or reset the draft"
        );
    }
    fn assert_error(
        &self,
        req: &DiscoveryChatTurnRequest,
        id: &str,
        code: &str,
    ) {
        let result = report(req, id);
        assert_eq!(result["validated"], false);
        assert_eq!(result["accepted"], false);
        assert_eq!(result["revision"], 1);
        assert_eq!(result["error_code"], code);
    }
    fn answer(
        &self,
        req: &DiscoveryChatTurnRequest,
        ordinal: usize,
    ) -> Vec<DiscoveryToolCall> {
        match ordinal {
            0 => {
                let mut calls = vec![read("initial", true)];
                if matches!(self.mode, DraftMode::Construct) {
                    for (id, path) in [
                        ("filters", "/hard_filters"),
                        ("criteria", "/semantic_criteria"),
                        ("logic", "/logic"),
                    ] {
                        calls.push(tool(
                            id,
                            "read_plan",
                            json!({"include_schema":false,"paths":[path]}),
                        ));
                    }
                }
                calls
            }
            1 => {
                let mut expected = self.initial(req);
                let (criteria, logic) = self.sections(req);
                expected["semantic_criteria"] = criteria.clone();
                expected["logic"] = logic.clone();
                *self.expected_draft.lock().unwrap() = Some(expected);
                let edits = if matches!(self.mode, DraftMode::Construct) {
                    json!([set("/semantic_criteria", criteria)])
                } else {
                    json!([
                        set("/semantic_criteria", criteria),
                        set("/logic", logic)
                    ])
                };
                vec![edit("construct", 0, edits)]
            }
            2 => {
                assert_edit(
                    req,
                    "construct",
                    1,
                    if matches!(self.mode, DraftMode::Construct) {
                        1
                    } else {
                        2
                    },
                );
                match self.mode {
                    DraftMode::Construct => vec![edit(
                        "logic-edit",
                        1,
                        json!([set("/logic", self.sections(req).1)]),
                    )],
                    DraftMode::Repair
                    | DraftMode::Exhausted
                    | DraftMode::Revoked => vec![submit("submit-1", 1)],
                    DraftMode::BadEdit(BadEdit::InvalidJson) => vec![edit(
                        "bad-edit",
                        1,
                        json!([
                            set("/semantic_criteria/0/question", json!("A change that must roll back")),
                            {"path":"/logic","json":"{"}
                        ]),
                    )],
                    DraftMode::BadEdit(BadEdit::Stale) => vec![edit(
                        "bad-edit",
                        0,
                        json!([set(
                            "/semantic_criteria/0/question",
                            json!("A stale change")
                        )]),
                    )],
                    DraftMode::BadEdit(BadEdit::Immutable) => vec![edit(
                        "bad-edit",
                        1,
                        json!([set("/hard_filters/min_year", json!(2020))]),
                    )],
                    DraftMode::Mixed(kind) => {
                        let change = edit(
                            "mixed-edit",
                            1,
                            json!([set(
                                "/semantic_criteria/0/question",
                                json!("Ambiguous change")
                            )]),
                        );
                        let other = match kind {
                            MixedBatch::TwoEdits => edit(
                                "mixed-other",
                                1,
                                json!([set(
                                    "/semantic_criteria/0/scope",
                                    json!("Ambiguous scope")
                                )]),
                            ),
                            MixedBatch::EditAndSubmit => {
                                submit("mixed-other", 1)
                            }
                            MixedBatch::ReadAndEdit => {
                                read("mixed-other", false)
                            }
                        };
                        vec![change, other]
                    }
                    DraftMode::Cancelled
                    | DraftMode::TransportRejected(_, _) => {
                        unreachable!(
                            "An interrupted or rejected response produces no native call batch"
                        )
                    }
                }
            }
            3 => match self.mode {
                DraftMode::Construct => {
                    assert_edit(req, "logic-edit", 2, 1);
                    vec![submit("accepted", 2)]
                }
                DraftMode::Repair => {
                    assert_rejected(req, "submit-1");
                    vec![read("retained", true)]
                }
                DraftMode::Exhausted => {
                    assert_rejected(req, "submit-1");
                    vec![submit("submit-2", 1)]
                }
                DraftMode::BadEdit(error) => {
                    self.assert_error(
                        req,
                        "bad-edit",
                        match error {
                            BadEdit::InvalidJson => "invalid_json",
                            BadEdit::Stale => "stale_revision",
                            BadEdit::Immutable => "immutable_path",
                        },
                    );
                    vec![read("retained", false)]
                }
                DraftMode::Mixed(_) => {
                    for id in ["mixed-edit", "mixed-other"] {
                        self.assert_error(req, id, "ambiguous_mutation_batch");
                    }
                    vec![read("retained", false)]
                }
                DraftMode::TransportRejected(_, false) => {
                    // The usage-bearing provider error has no replayable content/calls.
                    // Its entire attributed response was discarded, not appended to the
                    // transcript as an assistant turn or a made-up partial tool result.
                    assert_eq!(
                        req.messages
                            .iter()
                            .filter(|m| m["role"] == "assistant")
                            .count(),
                        2
                    );
                    assert_eq!(
                        req.messages
                            .iter()
                            .filter(|m| m["role"] == "tool")
                            .count(),
                        2
                    );
                    vec![read("retained", false)]
                }
                _ => panic!(
                    "External cancellation or authority change must stop planning"
                ),
            },
            4 => match self.mode {
                DraftMode::Repair => {
                    self.assert_retained(req);
                    vec![edit(
                        "repair-leaf",
                        1,
                        json!([set(
                            "/semantic_criteria/0/required_fields/0",
                            json!("description")
                        )]),
                    )]
                }
                DraftMode::Exhausted => {
                    assert_rejected(req, "submit-2");
                    vec![submit("submit-3", 1)]
                }
                DraftMode::BadEdit(_)
                | DraftMode::Mixed(_)
                | DraftMode::TransportRejected(_, false) => {
                    self.assert_retained(req);
                    vec![submit("accepted", 1)]
                }
                _ => panic!("Accepted draft must leave planning immediately"),
            },
            5 if matches!(self.mode, DraftMode::Repair) => {
                assert_edit(req, "repair-leaf", 2, 1);
                vec![submit("accepted", 2)]
            }
            _ => panic!("Unexpected editable planner dispatch {ordinal}"),
        }
    }
}

#[async_trait]
impl DiscoveryPipelineProvider for DraftProvider {
    async fn chat(
        &self,
        req: DiscoveryChatTurnRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        if req.stage != DiscoveryGenerationStage::Planning {
            return DiscoveryPipelineProvider::chat(
                self.selection.as_ref(),
                req,
                options,
            )
            .await;
        }
        assert_eq!(
            options.max_retries, None,
            "router configuration owns the bounded retry policy"
        );
        for name in ["read_plan", "edit_plan", "submit_plan"] {
            assert!(
                req.tools.iter().any(|t| t.name == name),
                "Editable planning must expose {name}"
            );
        }
        self.requests.lock().unwrap().push(req.clone());
        assert_eq!(sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM semantic_discovery_evaluations e JOIN semantic_discovery_runs r ON r.id=e.proposal_id WHERE r.owner_id=$1"
        ).bind(self.owner).fetch_one(&self.pool).await.unwrap(), 0,
            "Neither rejected submissions nor successfully edited drafts authorize corpus evaluation");
        assert_eq!(self.selection.classifications.load(Ordering::Relaxed), 0);
        assert_eq!(self.selection.researches.load(Ordering::Relaxed), 0);
        let ordinal = self.planning.fetch_add(1, Ordering::Relaxed);
        let planning_ledger:(i64,i32)=sqlx::query_as("SELECT accounted_tokens,charged_requests FROM semantic_discovery_runs WHERE owner_id=$1 AND status='running'")
            .bind(self.owner).fetch_one(&self.pool).await.unwrap();
        assert_eq!(
            planning_ledger,
            (
                i64::try_from(ordinal * 10).unwrap(),
                i32::try_from(ordinal + 1).unwrap()
            ),
            "Before evaluation, prior planning responses settle once and only the current call is reserved"
        );
        if ordinal == 2
            && let DraftMode::TransportRejected(reason, revoke) = self.mode
        {
            assert_edit(&req, "construct", 1, 2);
            if revoke {
                sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1")
                    .bind(self.owner).execute(&self.pool).await.unwrap();
            }
            return Err(IntelligenceProviderError::PlanningDraftRejected {
                reason,
                usage: IntelligenceTokenUsage {
                    total_tokens: Some(10),
                    ..Default::default()
                },
            });
        }
        if ordinal == 2
            && matches!(self.mode, DraftMode::Cancelled | DraftMode::Revoked)
        {
            assert_edit(&req, "construct", 1, 2);
            if matches!(self.mode, DraftMode::Cancelled) {
                self.dispatched.notify_one();
                return std::future::pending().await;
            }
            // Follow the policy protocol explicitly: the revision is the authority fence,
            // rather than deleting a grant without changing its revision.
            sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1")
                .bind(self.owner).execute(&self.pool).await.unwrap();
        }
        Ok(ProtocolProvider::response(None, self.answer(&req, ordinal)))
    }
    async fn classify(
        &self,
        r: DiscoveryClassificationRequest,
        o: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        DiscoveryPipelineProvider::classify(self.selection.as_ref(), r, o).await
    }
    async fn research(
        &self,
        r: DiscoveryResearchRequest,
        o: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
        DiscoveryPipelineProvider::research(self.selection.as_ref(), r, o).await
    }
}

async fn draft_setup(
    pool: &PgPool,
    mode: DraftMode,
) -> (Fixture, Arc<DraftProvider>, Arc<IntelligenceRunManager>) {
    let (f, _, _) = setup(pool, Mode::Semantic, false).await;
    let provider = Arc::new(DraftProvider {
        mode,
        pool: pool.clone(),
        owner: f.owner,
        planning: AtomicUsize::new(0),
        requests: Mutex::new(vec![]),
        expected_draft: Mutex::new(None),
        selection: ScriptedProvider::new(vec![Step::PickAll]),
        dispatched: Notify::new(),
    });
    let runtime = Arc::new(
        IntelligenceRunManager::from_repositories(
            IntelligenceRunManagerConfig {
                enabled: true,
                provider_name: "openrouter".into(),
                default_model: Some(NEMOTRON_MODEL.into()),
                total_timeout: Duration::from_secs(180),
                model_timeout: Duration::from_secs(60),
                ..Default::default()
            },
            Arc::new(PostgresIntelligenceRepository::new(pool.clone())),
            Arc::new(PostgresQueryRepository::new(pool.clone())),
            ScriptedProvider::new(vec![]),
        )
        .with_discovery_pipeline_provider(provider.clone()),
    );
    (f, provider, runtime)
}

async fn assert_accounting(
    pool: &PgPool,
    id: Uuid,
    tokens: i64,
    planning_dispatches: usize,
    selection: &ScriptedProvider,
) {
    let actual:(i64,i32,bool)=sqlx::query_as("SELECT accounted_tokens,charged_requests,usage_known FROM semantic_discovery_runs WHERE id=$1")
        .bind(id).fetch_one(pool).await.unwrap();
    let selector_dispatches = selection.typed_calls.lock().unwrap().len();
    let evidence_dispatches = selection.classifications.load(Ordering::Relaxed)
        + selection.researches.load(Ordering::Relaxed);
    assert_eq!(
        actual,
        (
            tokens,
            i32::try_from(
                planning_dispatches + selector_dispatches + evidence_dispatches
            )
            .unwrap(),
            false
        ),
        "Token receipts settle once; every planning, selection and evidence call is reserved. Super's unknown initial usage remains sticky."
    );
}
async fn assert_no_evaluation(pool: &PgPool, owner: Uuid) {
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM semantic_discovery_evaluations e JOIN semantic_discovery_runs r ON r.id=e.proposal_id WHERE r.owner_id=$1")
        .bind(owner).fetch_one(pool).await.unwrap(), 0);
}
fn assert_accepted(events: &[Value], repairs: u64) {
    let outcome = if repairs == 0 {
        "not_needed"
    } else {
        "accepted"
    };
    assert!(events.iter().any(|e| e["repair_outcome"] == outcome
        && e["validation_repairs"] == repairs));
    assert!(events.iter().any(|e| e["tool"] == "submit_plan"
        && e["validated"] == true
        && e["outcome"]["accepted"] == true));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn schema_guided_section_edits_submit_without_full_plan_generation(
    pool: PgPool,
) {
    let (f, p, runtime) = draft_setup(&pool, DraftMode::Construct).await;
    let (id, run_id, result) = execute(&f, &runtime).await;
    let proposal = result.unwrap();
    assert_eq!(proposal.choices.len(), 3);
    assert!(proposal.evaluation.as_ref().unwrap().complete);
    assert_eq!(
        proposal.query_plan.as_ref().unwrap().semantic_criteria[0].id,
        "appeal"
    );
    assert_eq!(p.planning.load(Ordering::Relaxed), 4);
    assert_accepted(&audit(&runtime, run_id, f.owner).await, 0);
    assert_accounting(
        &pool,
        id,
        50,
        p.planning.load(Ordering::Relaxed),
        p.selection.as_ref(),
    )
    .await;
    let requests = p.requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    assert_eq!(
        requests[0]
            .tools
            .iter()
            .filter(|t| ["read_plan", "edit_plan", "submit_plan"]
                .contains(&t.name.as_str()))
            .count(),
        3
    );
    // The only model outputs in these requests are native calls and section-value strings.
    for message in requests
        .iter()
        .flat_map(|r| &r.messages)
        .filter(|m| m["role"] == "assistant")
    {
        assert!(message["content"].is_null());
        assert!(!message["tool_calls"].as_array().unwrap().is_empty());
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn rejected_schema_submission_retains_draft_and_repairs_the_reported_leaf(
    pool: PgPool,
) {
    let (f, p, runtime) = draft_setup(&pool, DraftMode::Repair).await;
    let (id, run_id, result) = execute(&f, &runtime).await;
    let proposal = result.unwrap();
    assert_eq!(proposal.choices.len(), 3);
    assert_eq!(p.planning.load(Ordering::Relaxed), 6);
    assert_eq!(
        serde_json::to_value(
            &proposal.query_plan.as_ref().unwrap().semantic_criteria[0]
                .required_fields
        )
        .unwrap(),
        json!(["description"])
    );
    let events = audit(&runtime, run_id, f.owner).await;
    assert_accepted(&events, 1);
    assert!(events.iter().any(|e| e["repair_outcome"] == "accepted"
        && e["last_rejection_reason"] == "plan_schema"));
    let rejected = events
        .iter()
        .find(|e| e["reason"] == "plan_schema" && e["schema_issues"].is_array())
        .unwrap();
    assert!(
        rejected["schema_issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["schema_path"] == "/$defs/required_field/enum"
                && v["keyword"] == "enum")
    );
    let persisted = serde_json::to_string(&events).unwrap();
    for private in [
        "unsupported-model-field",
        "private-draft-schema-marker",
        "instance_path",
        "/semantic_criteria/0/required_fields/0",
    ] {
        assert!(
            !persisted.contains(private),
            "Public audit must not copy model values or model-owned instance paths: {private}"
        );
    }
    assert_accounting(
        &pool,
        id,
        70,
        p.planning.load(Ordering::Relaxed),
        p.selection.as_ref(),
    )
    .await;
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn third_invalid_submission_exhausts_two_repairs_without_evaluating(
    pool: PgPool,
) {
    let (f, p, runtime) = draft_setup(&pool, DraftMode::Exhausted).await;
    let (id, run_id, result) = execute(&f, &runtime).await;
    let MediaError::DiscoveryFailed(failure) = result.unwrap_err() else {
        panic!("Expected typed failed submission")
    };
    assert_eq!(failure.kind, DiscoveryFailureKind::ProviderOutput);
    assert_eq!(failure.stage, DiscoveryFailureStage::Planning);
    assert_eq!(failure.reason, Some(DiscoveryFailureReason::PlanSchema));
    assert!(failure.retryable);
    assert_eq!(failure.details.validation_repairs, Some(2));
    assert_eq!(failure.details.model_dispatches, Some(5));
    let operation = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap();
    assert_eq!(operation.record.failure, Some(failure.clone()));
    assert_eq!(
        operation.record.error.as_deref(),
        Some(failure.message.as_str())
    );
    assert!(operation.record.proposal.is_none());
    assert_eq!(p.planning.load(Ordering::Relaxed), 5);
    assert_no_evaluation(&pool, f.owner).await;
    let events = audit(&runtime, run_id, f.owner).await;
    assert_eq!(
        events
            .iter()
            .filter(|e| e["reason"] == "plan_schema"
                && e["schema_issues"].is_array())
            .count(),
        3
    );
    assert!(!events.iter().any(|e| e["repair_outcome"] == "accepted"));
    let public = serde_json::to_string(&(events, failure)).unwrap();
    assert!(!public.contains("unsupported-model-field"));
    assert!(!public.contains("private-draft-schema-marker"));
    assert_accounting(
        &pool,
        id,
        50,
        p.planning.load(Ordering::Relaxed),
        p.selection.as_ref(),
    )
    .await;
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn malformed_stale_and_immutable_edits_are_atomic_without_consuming_submit_repairs(
    pool: PgPool,
) {
    for bad in [BadEdit::InvalidJson, BadEdit::Stale, BadEdit::Immutable] {
        let (f, p, runtime) = draft_setup(&pool, DraftMode::BadEdit(bad)).await;
        let (id, run_id, result) = execute(&f, &runtime).await;
        assert_eq!(result.unwrap().choices.len(), 3);
        assert_eq!(p.planning.load(Ordering::Relaxed), 5);
        assert_accepted(&audit(&runtime, run_id, f.owner).await, 0);
        assert_accounting(
            &pool,
            id,
            60,
            p.planning.load(Ordering::Relaxed),
            p.selection.as_ref(),
        )
        .await;
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn mixed_mutation_batches_neither_apply_edits_nor_submit_a_draft(
    pool: PgPool,
) {
    for mixed in [
        MixedBatch::TwoEdits,
        MixedBatch::EditAndSubmit,
        MixedBatch::ReadAndEdit,
    ] {
        let (f, p, runtime) = draft_setup(&pool, DraftMode::Mixed(mixed)).await;
        let (id, run_id, result) = execute(&f, &runtime).await;
        assert_eq!(result.unwrap().choices.len(), 3);
        assert_eq!(p.planning.load(Ordering::Relaxed), 5);
        assert_accepted(&audit(&runtime, run_id, f.owner).await, 0);
        assert_accounting(
            &pool,
            id,
            60,
            p.planning.load(Ordering::Relaxed),
            p.selection.as_ref(),
        )
        .await;
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn attributed_draft_transport_rejections_discard_the_batch_and_settle_usage_once(
    pool: PgPool,
) {
    for reason in [
        IntelligencePlanningDraftRejectionReason::ContentShape,
        IntelligencePlanningDraftRejectionReason::ToolArguments,
    ] {
        for revoke in [false, true] {
            let (f, p, runtime) = draft_setup(
                &pool,
                DraftMode::TransportRejected(reason, revoke),
            )
            .await;
            let (id, run_id, result) = execute(&f, &runtime).await;
            if revoke {
                assert!(matches!(result, Err(MediaError::Conflict(_))));
                assert_eq!(
                    p.planning.load(Ordering::Relaxed),
                    3,
                    "A discarded response cannot authorize redispatch after access changes"
                );
                assert_no_evaluation(&pool, f.owner).await;
                assert!(
                    !audit(&runtime, run_id, f.owner)
                        .await
                        .iter()
                        .any(|e| e["outcome"]["accepted"] == true)
                );
                assert_accounting(
                    &pool,
                    id,
                    30,
                    p.planning.load(Ordering::Relaxed),
                    p.selection.as_ref(),
                )
                .await;
            } else {
                assert_eq!(result.unwrap().choices.len(), 3);
                assert_eq!(p.planning.load(Ordering::Relaxed), 5);
                let repairs = u64::from(matches!(
                    reason,
                    IntelligencePlanningDraftRejectionReason::ContentShape
                ));
                assert_accepted(
                    &audit(&runtime, run_id, f.owner).await,
                    repairs,
                );
                assert_accounting(
                    &pool,
                    id,
                    60,
                    p.planning.load(Ordering::Relaxed),
                    p.selection.as_ref(),
                )
                .await;
            }
        }
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn revoked_authority_after_edits_blocks_submission_and_evaluation(
    pool: PgPool,
) {
    let (f, p, runtime) = draft_setup(&pool, DraftMode::Revoked).await;
    let (id, run_id, result) = execute(&f, &runtime).await;
    assert!(matches!(result, Err(MediaError::Conflict(_))));
    assert_eq!(p.planning.load(Ordering::Relaxed), 3);
    assert_no_evaluation(&pool, f.owner).await;
    assert_eq!(p.selection.classifications.load(Ordering::Relaxed), 0);
    assert_eq!(p.selection.researches.load(Ordering::Relaxed), 0);
    assert!(
        !audit(&runtime, run_id, f.owner)
            .await
            .iter()
            .any(|e| e["repair_outcome"] == "accepted")
    );
    assert_accounting(
        &pool,
        id,
        30,
        p.planning.load(Ordering::Relaxed),
        p.selection.as_ref(),
    )
    .await;
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn cancellation_during_draft_blocks_submission_and_keeps_usage_conservative(
    pool: PgPool,
) {
    let (f, p, runtime) = draft_setup(&pool, DraftMode::Cancelled).await;
    let prepared = runtime
        .prepare_discovery(
            f.corpus.clone(),
            f.request.clone(),
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap();
    let id = prepared.proposal_id;
    let run_id = prepared.run_id;
    let active = runtime.clone();
    let task =
        tokio::spawn(async move { active.execute_discovery(prepared).await });
    tokio::time::timeout(Duration::from_secs(10), p.dispatched.notified())
        .await
        .unwrap();
    runtime
        .cancel_run(
            run_id,
            Some(f.owner),
            IntelligenceRunCancelRequest::default(),
        )
        .await
        .unwrap();
    assert!(matches!(task.await.unwrap(), Err(MediaError::Cancelled(_))));
    assert_eq!(p.planning.load(Ordering::Relaxed), 3);
    let operation = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap();
    assert_eq!(
        operation.record.failure.as_ref().unwrap().kind,
        DiscoveryFailureKind::Cancelled
    );
    assert!(operation.record.proposal.is_none());
    assert_no_evaluation(&pool, f.owner).await;
    assert_eq!(p.selection.classifications.load(Ordering::Relaxed), 0);
    assert_eq!(p.selection.researches.load(Ordering::Relaxed), 0);
    assert!(
        !audit(&runtime, run_id, f.owner)
            .await
            .iter()
            .any(|e| e["repair_outcome"] == "accepted")
    );
    assert_accounting(
        &pool,
        id,
        20,
        p.planning.load(Ordering::Relaxed),
        p.selection.as_ref(),
    )
    .await;
}
