//! Accumulated authoring state must not be replayed into a smaller conversation.
use super::*;

const WINDOW: usize = 96 * 1024;
const CHUNK: usize = 30 * 1024;

#[derive(Clone, Copy)]
enum LargeMode {
    Incremental,
    Compatibility,
}
struct LargeProvider {
    mode: LargeMode,
    base: Arc<DraftProvider>,
}

fn small_section(index: usize) -> Value {
    json!({"id":format!("temporary-{index}"),"interpretation":format!("private-small-{index}-{}", "x".repeat(CHUNK))})
}
fn large_section() -> Value {
    json!({"id":"temporary-large","chunks":(0..4).map(|i|format!("private-large-{i}-{}", "x".repeat(CHUNK))).collect::<Vec<_>>()})
}
fn partial_read(id: &str, paths: &[&str]) -> DiscoveryToolCall {
    tool(
        id,
        "read_plan",
        json!({"include_schema":false,"paths":paths}),
    )
}
fn assert_window_error(value: &Value, revision: u64) {
    assert_eq!(value["validated"], false);
    assert_eq!(value["accepted"], false);
    assert_eq!(value["error_code"], "read_window_bound");
    assert_eq!(value["revision"], revision);
    assert_eq!(value["max_read_bytes"], WINDOW);
    assert_eq!(value["max_retained_bytes"], 24 * WINDOW);
    assert!(value["instruction"].as_str().unwrap().contains("narrower"));
    assert!(
        value.get("schema").is_none(),
        "A rejected cumulative read must not reattach another oversized schema"
    );
}
fn assert_paired_transcript(req: &DiscoveryChatTurnRequest) {
    assert!(
        serde_json::to_vec(&req.messages).unwrap().len() <= WINDOW,
        "Accumulated document state must remain separate from the bounded model transcript"
    );
    assert_eq!(req.messages[0]["role"], "system");
    assert_eq!(req.messages[1]["role"], "user");
    let initial: Value =
        serde_json::from_str(req.messages[1]["content"].as_str().unwrap())
            .unwrap();
    assert!(
        initial["request"].is_object(),
        "The immutable initial request must survive compaction"
    );
    let mut calls = std::collections::BTreeMap::new();
    let mut results = std::collections::BTreeMap::new();
    for message in &req.messages {
        if message["role"] == "assistant"
            && let Some(batch) = message["tool_calls"].as_array()
        {
            for call in batch {
                *calls.entry(call["id"].as_str().unwrap()).or_insert(0usize) +=
                    1;
            }
        } else if message["role"] == "tool" {
            *results
                .entry(message["tool_call_id"].as_str().unwrap())
                .or_insert(0usize) += 1;
        }
    }
    assert_eq!(
        calls, results,
        "A compacted native exchange must remove both assistant and all tool results; no orphan IDs may reach the next model call"
    );
    assert!(calls.values().all(|count| *count == 1));
}
fn compact_receipt(req: &DiscoveryChatTurnRequest) -> Value {
    req.messages.iter().rev().filter(|m|m["role"]=="user")
        .filter_map(|m|serde_json::from_str::<Value>(m["content"].as_str().unwrap()).ok())
        .find_map(|v|v.get("server_owned_plan_receipt").cloned())
        .expect("An accepted oversized native exchange requires a compact server-owned revision receipt")
}

impl LargeProvider {
    fn read_retained_piece(
        &self,
        req: &DiscoveryChatTurnRequest,
        index: usize,
    ) {
        let value = report(req, &format!("piece-{index}"));
        assert_eq!(value["validated"], true);
        assert_eq!(value["revision"], 5);
        let expected = self.base.expected_draft.lock().unwrap();
        let expected = expected.as_ref().unwrap();
        let sections = value["sections"].as_array().unwrap();
        assert_eq!(sections.len(), 5);
        for section in sections {
            let path = section["path"].as_str().unwrap();
            assert_eq!(section["exists"], true);
            assert_eq!(
                &section["value"],
                expected.pointer(path).unwrap(),
                "Targeted reads must return complete exact retained sections after rejected parallel reads"
            );
        }
    }
    fn read_piece(index: usize) -> DiscoveryToolCall {
        partial_read(
            &format!("piece-{index}"),
            &[
                "/version",
                "/hard_filters",
                &format!("/assumptions/{index}"),
                "/assumptions/4/id",
                &format!("/assumptions/4/chunks/{index}"),
            ],
        )
    }
    fn incremental(
        &self,
        req: &DiscoveryChatTurnRequest,
        ordinal: usize,
    ) -> Vec<DiscoveryToolCall> {
        match ordinal {
            0 => vec![read("initial", true)],
            1 => {
                let mut expected = self.base.initial(req);
                let (criteria, logic) = self.base.sections(req);
                expected["semantic_criteria"] = criteria.clone();
                expected["logic"] = logic.clone();
                expected["assumptions"] = json!(
                    (0..4)
                        .map(small_section)
                        .chain(std::iter::once(large_section()))
                        .collect::<Vec<_>>()
                );
                assert!(
                    serde_json::to_vec(&expected).unwrap().len() > 2 * WINDOW
                );
                *self.base.expected_draft.lock().unwrap() = Some(expected);
                vec![edit(
                    "small-0",
                    0,
                    json!([
                        set("/semantic_criteria", criteria),
                        set("/logic", logic),
                        set("/assumptions/-", small_section(0))
                    ]),
                )]
            }
            2..=4 => {
                let index = ordinal - 1;
                assert_edit(
                    req,
                    &format!("small-{}", index - 1),
                    index as u64,
                    if index == 1 { 3 } else { 1 },
                );
                let call = edit(
                    &format!("small-{index}"),
                    index as u64,
                    json!([set("/assumptions/-", small_section(index))]),
                );
                assert!(
                    serde_json::to_vec(&call.arguments).unwrap().len() < WINDOW
                );
                vec![call]
            }
            5 => {
                assert_edit(req, "small-3", 4, 1);
                let call = edit(
                    "large-native-edit",
                    4,
                    json!([set("/assumptions/-", large_section())]),
                );
                assert!(
                    serde_json::to_vec(&call.arguments).unwrap().len() > WINDOW,
                    "This accepted edit itself exceeds the conversation window, independently of older exchanges"
                );
                vec![call]
            }
            6 => {
                let receipt = compact_receipt(req);
                assert_eq!(receipt["revision"], 5);
                assert_eq!(receipt["validated"], true);
                assert_eq!(receipt["applied_edits"], 1);
                let transcript = serde_json::to_string(&req.messages).unwrap();
                assert!(!transcript.contains("large-native-edit"));
                assert!(
                    !transcript.contains("private-large-"),
                    "Oversized model argument must be kept in the server draft, not replayed into the transcript"
                );
                (0..4)
                    .map(|index| {
                        partial_read(
                            &format!("overflow-{index}"),
                            &[&format!("/assumptions/{index}")],
                        )
                    })
                    .collect()
            }
            7 => {
                for index in 0..4 {
                    assert_window_error(
                        &report(req, &format!("overflow-{index}")),
                        5,
                    );
                }
                vec![Self::read_piece(0)]
            }
            8..=10 => {
                let previous = ordinal - 8;
                self.read_retained_piece(req, previous);
                vec![Self::read_piece(previous + 1)]
            }
            11 => {
                self.read_retained_piece(req, 3);
                vec![edit(
                    "clear-temporary",
                    5,
                    json!([set("/assumptions", json!([]))]),
                )]
            }
            12 => {
                assert_edit(req, "clear-temporary", 6, 1);
                vec![submit("accepted-large-draft", 6)]
            }
            _ => panic!("Accepted large draft must leave authoring"),
        }
    }
    fn compatibility(
        &self,
        req: &DiscoveryChatTurnRequest,
        ordinal: usize,
    ) -> DiscoveryChatTurnResponse {
        let calls = match ordinal {
            0 => {
                let mut bad = ProtocolProvider::draft(req, true, true);
                bad["semantic_criteria"][0]["required_fields"] =
                    json!(["unsupported-model-field"]);
                bad["assumptions"] = json!([{"id":"temporary-full-answer","interpretation":format!("private-full-answer-{}", "x".repeat(4 * CHUNK))}]);
                assert!(serde_json::to_vec(&bad).unwrap().len() > WINDOW);
                *self.base.expected_draft.lock().unwrap() = Some(bad.clone());
                return ProtocolProvider::response(Some(bad), vec![]);
            }
            1 => {
                let transcript = serde_json::to_string(&req.messages).unwrap();
                assert!(!transcript.contains("private-full-answer-"));
                assert!(
                    !req.messages.iter().any(|m| m["role"] == "assistant"),
                    "The rejected oversized complete answer must not be replayed"
                );
                assert!(
                    req.messages.iter().filter(|m| m["role"] == "user").any(
                        |m| {
                            let text = m["content"].as_str().unwrap();
                            text.contains("\"draft_imported\":true")
                                && text.contains("\"draft_revision\":1")
                        }
                    )
                );
                vec![read("import-too-large", false)]
            }
            2 => {
                assert_window_error(&report(req, "import-too-large"), 1);
                vec![partial_read(
                    "imported-sections",
                    &["/semantic_criteria", "/logic", "/assumptions/0/id"],
                )]
            }
            3 => {
                let value = report(req, "imported-sections");
                assert_eq!(value["validated"], true);
                assert_eq!(value["revision"], 1);
                let expected = self.base.expected_draft.lock().unwrap();
                let expected = expected.as_ref().unwrap();
                for section in value["sections"].as_array().unwrap() {
                    assert_eq!(
                        &section["value"],
                        expected
                            .pointer(section["path"].as_str().unwrap())
                            .unwrap()
                    );
                }
                vec![edit(
                    "repair-imported",
                    1,
                    json!([
                        set("/assumptions", json!([])),
                        set(
                            "/semantic_criteria/0/required_fields/0",
                            json!("description")
                        )
                    ]),
                )]
            }
            4 => {
                assert_edit(req, "repair-imported", 2, 2);
                vec![submit("accepted-imported", 2)]
            }
            _ => panic!(
                "A repaired imported draft must be submitted without reauthoring it"
            ),
        };
        ProtocolProvider::response(None, calls)
    }
}

#[async_trait]
impl DiscoveryPipelineProvider for LargeProvider {
    async fn chat(
        &self,
        req: DiscoveryChatTurnRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        if req.stage != DiscoveryGenerationStage::Planning {
            return DiscoveryPipelineProvider::chat(
                self.base.selection.as_ref(),
                req,
                options,
            )
            .await;
        }
        assert_eq!(
            options.max_retries, None,
            "router configuration owns the bounded retry policy"
        );
        assert_paired_transcript(&req);
        assert_no_evaluation(&self.base.pool, self.base.owner).await;
        assert_eq!(
            self.base.selection.classifications.load(Ordering::Relaxed),
            0
        );
        assert_eq!(self.base.selection.researches.load(Ordering::Relaxed), 0);
        self.base.requests.lock().unwrap().push(req.clone());
        let ordinal = self.base.planning.fetch_add(1, Ordering::Relaxed);
        let ledger:(i64,i32)=sqlx::query_as("SELECT accounted_tokens,charged_requests FROM semantic_discovery_runs WHERE owner_id=$1 AND status='running'")
            .bind(self.base.owner).fetch_one(&self.base.pool).await.unwrap();
        assert_eq!(
            ledger,
            (
                i64::try_from(ordinal * 10).unwrap(),
                i32::try_from(ordinal + 1).unwrap()
            )
        );
        Ok(match self.mode {
            LargeMode::Incremental => ProtocolProvider::response(
                None,
                self.incremental(&req, ordinal),
            ),
            LargeMode::Compatibility => self.compatibility(&req, ordinal),
        })
    }
    async fn classify(
        &self,
        r: DiscoveryClassificationRequest,
        o: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        DiscoveryPipelineProvider::classify(self.base.selection.as_ref(), r, o)
            .await
    }
    async fn research(
        &self,
        r: DiscoveryResearchRequest,
        o: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
        DiscoveryPipelineProvider::research(self.base.selection.as_ref(), r, o)
            .await
    }
}
async fn large_setup(
    pool: &PgPool,
    mode: LargeMode,
) -> (Fixture, Arc<LargeProvider>, Arc<IntelligenceRunManager>) {
    let (f, base, _) =
        draft_setup(pool, DraftMode::BadEdit(BadEdit::Immutable)).await;
    let provider = Arc::new(LargeProvider { mode, base });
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

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn accumulated_large_draft_compacts_native_exchanges_and_parallel_reads_without_losing_sections(
    pool: PgPool,
) {
    let (f, p, runtime) = large_setup(&pool, LargeMode::Incremental).await;
    let (id, run_id, result) = execute(&f, &runtime).await;
    let proposal = result.unwrap();
    assert_eq!(proposal.choices.len(), 3);
    assert!(proposal.evaluation.as_ref().unwrap().complete);
    assert!(proposal.query_plan.as_ref().unwrap().assumptions.is_empty());
    assert_eq!(p.base.planning.load(Ordering::Relaxed), 13);
    assert_accepted(&audit(&runtime, run_id, f.owner).await, 0);
    assert_accounting(
        &pool,
        id,
        140,
        p.base.planning.load(Ordering::Relaxed),
        p.base.selection.as_ref(),
    )
    .await;
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn oversized_rejected_complete_answer_imports_editable_sections_for_targeted_repair_without_replay(
    pool: PgPool,
) {
    let (f, p, runtime) = large_setup(&pool, LargeMode::Compatibility).await;
    let (id, run_id, result) = execute(&f, &runtime).await;
    let proposal = result.unwrap();
    assert_eq!(proposal.choices.len(), 3);
    assert!(proposal.evaluation.as_ref().unwrap().complete);
    assert!(proposal.query_plan.as_ref().unwrap().assumptions.is_empty());
    assert_eq!(p.base.planning.load(Ordering::Relaxed), 5);
    let events = audit(&runtime, run_id, f.owner).await;
    assert_accepted(&events, 1);
    assert!(events.iter().any(|e| e["repair_outcome"] == "accepted"
        && e["last_rejection_reason"] == "plan_schema"));
    let public = serde_json::to_string(&events).unwrap();
    assert!(!public.contains("private-full-answer-"));
    assert!(!public.contains("instance_path"));
    assert_accounting(
        &pool,
        id,
        60,
        p.base.planning.load(Ordering::Relaxed),
        p.base.selection.as_ref(),
    )
    .await;
}
