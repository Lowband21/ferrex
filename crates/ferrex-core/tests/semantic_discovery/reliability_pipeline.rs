//! Real repository/runtime contracts with a scripted typed provider, no paid calls.
use super::*;
use ferrex_core::{
    api::types::live_collections::CreateLiveCollectionFromProposalRequest,
    application::intelligence_runtime::semantic_discovery::pipeline::DiscoveryPipelineProvider,
    database::repositories::live_collections::LiveCollectionRepository,
    infra::intelligence::{
        DiscoveryChatTurnRequest, DiscoveryChatTurnResponse,
        DiscoveryClassificationRequest, DiscoveryClassificationResponse,
        DiscoveryCriterionJudgment, DiscoveryGenerationStage,
        DiscoveryMissingValueStatus, DiscoveryResearchRequest,
        DiscoveryResearchResponse, DiscoverySourceExcerpt, DiscoveryToolCall,
    },
};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PipelineMode {
    Normal,
    EvidenceRead,
    EvidenceUnread,
    SharedEvidence,
    MissingEvidence,
    BudgetStop,
    UnavailableClassifier,
    PendingClassifier,
    PendingPlan,
    EmptySemantics,
    WrongIdentity,
    WrongIdentityThenCorrect,
    DuplicateThenCorrect,
    UnknownReferenceThenCorrect,
    InvalidJsonThenCorrect,
    TaggedJsonThenCorrect,
    TaggedSchemaThenCorrect,
    UntaggedToolSchema,
    PendingFinal,
    WrongIdentityPaidStop,
    RepeatRetainedKeep,
    BadCitations,
    BadRationales,
    PageAfter256,
    LongToolWalk,
    ToolBatchBoundary,
    ParallelResearch,
    OverlappingResearch,
    UnavailableResearch,
    UnavailableToolResearch,
    MissingResearchRoute,
    MissingToolResearchRoute,
    MissingParallelResearchRoute,
    UnavailableToolClassifier,
    CancelledToolResearch,
    BudgetStopToolResearch,
    InvalidToolBatch,
}
struct PipelineProvider {
    mode: PipelineMode,
    shared_targets: Mutex<Vec<MediaID>>,
    chats: AtomicUsize,
    classifications: AtomicUsize,
    researches: AtomicUsize,
    selection_turns: AtomicUsize,
    rationale_annotations: AtomicUsize,
    active: AtomicUsize,
    peak: AtomicUsize,
    dispatched: Notify,
    revoke_after_selection: Mutex<Option<(PgPool, Uuid)>>,
    mutate_reference_after_planning: Mutex<Option<(PgPool, MediaID)>>,
    planning_inputs: Mutex<Vec<Value>>,
    planning_schema_rejections: Mutex<Vec<String>>,
    selection_inputs: Mutex<Vec<DiscoveryChatTurnRequest>>,
    completed_tool_batches: Mutex<Vec<Vec<Value>>>,
    research_inputs: Mutex<Vec<(String, String)>>,
    research_active: AtomicUsize,
    research_peak: AtomicUsize,
    research_barrier: Option<tokio::sync::Barrier>,
    revoke_during_research: Mutex<Option<(PgPool, Uuid)>>,
    mutate_before_correction: Mutex<Option<(PgPool, Option<MediaID>)>>,
}
impl PipelineProvider {
    fn new(mode: PipelineMode) -> Arc<Self> {
        Arc::new(Self {
            mode,
            shared_targets: Mutex::new(Vec::new()),
            chats: AtomicUsize::new(0),
            classifications: AtomicUsize::new(0),
            researches: AtomicUsize::new(0),
            selection_turns: AtomicUsize::new(0),
            rationale_annotations: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            dispatched: Notify::new(),
            revoke_after_selection: Mutex::new(None),
            mutate_reference_after_planning: Mutex::new(None),
            planning_inputs: Mutex::new(Vec::new()),
            planning_schema_rejections: Mutex::new(Vec::new()),
            selection_inputs: Mutex::new(Vec::new()),
            completed_tool_batches: Mutex::new(Vec::new()),
            research_inputs: Mutex::new(Vec::new()),
            research_active: AtomicUsize::new(0),
            research_peak: AtomicUsize::new(0),
            research_barrier: (mode == PipelineMode::ParallelResearch)
                .then(|| tokio::sync::Barrier::new(4)),
            revoke_during_research: Mutex::new(None),
            mutate_before_correction: Mutex::new(None),
        })
    }
    fn calls(&self) -> usize {
        self.chats.load(Ordering::Relaxed)
            + self.classifications.load(Ordering::Relaxed)
            + self.researches.load(Ordering::Relaxed)
    }
}
fn complete(content: Value) -> DiscoveryChatTurnResponse {
    DiscoveryChatTurnResponse {
        message: json!({"role":"assistant","content":content.to_string()}),
        content: Some(content.to_string()),
        tool_calls: Vec::new(),
        model_snapshot: "scripted-dated-20261005".into(),
        response_model: "scripted".into(),
        provider: "fixture".into(),
        usage: json!({"total_tokens":10,"cost":0}),
    }
}
fn tool_calls_response(
    calls: Vec<DiscoveryToolCall>,
) -> DiscoveryChatTurnResponse {
    DiscoveryChatTurnResponse {
        message: json!({"role":"assistant","content":null,"tool_calls":calls.iter().map(|call|json!({"id":call.id,"type":"function","function":{"name":call.name,"arguments":call.arguments.to_string()}})).collect::<Vec<_>>()}),
        content: None,
        tool_calls: calls,
        model_snapshot: "scripted-dated-20261005".into(),
        response_model: "scripted".into(),
        provider: "fixture".into(),
        usage: json!({"total_tokens":10,"cost":0}),
    }
}
fn latest_completed_tool_batch(messages: &[Value]) -> Option<Vec<Value>> {
    let (index, assistant) = messages
        .iter()
        .enumerate()
        .rev()
        .find(|(_, message)| message["tool_calls"].is_array())?;
    let ids: std::collections::HashSet<_> = assistant["tool_calls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|call| call["id"].as_str().unwrap())
        .collect();
    let results: Vec<_> = messages[index + 1..]
        .iter()
        .filter(|message| message["role"] == "tool")
        .cloned()
        .collect();
    assert_eq!(
        results.len(),
        ids.len(),
        "The next model response must see the whole preceding tool batch"
    );
    let result_ids: std::collections::HashSet<_> = results
        .iter()
        .map(|message| message["tool_call_id"].as_str().unwrap())
        .collect();
    assert_eq!(result_ids, ids);
    Some(results)
}
fn selection_candidates(messages: &[Value]) -> Vec<Value> {
    let mut found = Vec::new();
    for message in messages.iter().rev() {
        let Some(content) = message["content"].as_str() else {
            continue;
        };
        let Ok(data) = serde_json::from_str::<Value>(content) else {
            continue;
        };
        let Some(candidates) = data["candidates"]
            .as_array()
            .or_else(|| data["initial_candidates"].as_array())
        else {
            continue;
        };
        for candidate in candidates {
            if !found.iter().any(|previous: &Value| {
                previous["evidence"]["reference"]
                    == candidate["evidence"]["reference"]
            }) {
                found.push(candidate.clone());
            }
        }
    }
    found
}
fn wire_filters(filters: &HardFilters) -> Value {
    let mut filters = serde_json::to_value(filters).unwrap();
    filters["genres_all"] = json!(
        filters["genres_all"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    );
    filters
}
fn assert_strict_wire_schema(schema: &Value) {
    fn walk(
        schema: &Value,
        root: &Value,
        definitions: &mut std::collections::HashSet<String>,
    ) {
        let object = schema.as_object().expect("Schema nodes must be objects");
        for keyword in object.keys() {
            assert!(
                matches!(
                    keyword.as_str(),
                    "$defs"
                        | "$ref"
                        | "type"
                        | "anyOf"
                        | "properties"
                        | "required"
                        | "additionalProperties"
                        | "items"
                        | "enum"
                        | "const"
                        | "format"
                        | "description"
                        | "minimum"
                        | "maximum"
                        | "minItems"
                        | "maxItems"
                        | "minLength"
                        | "maxLength"
                ),
                "Unsupported strict schema keyword: {keyword}"
            );
        }
        let mut constrained = false;
        if let Some(reference) = object.get("$ref") {
            let reference =
                reference.as_str().expect("Schema refs are strings");
            assert!(
                reference.starts_with("#/$defs/")
                    && reference.len() > "#/$defs/".len(),
                "Only local definition references are supported"
            );
            let target = root
                .pointer(&reference[1..])
                .expect("Schema reference must resolve in the same root");
            // Insert before descending: recursive expression definitions are
            // inspected completely once, while their back-edges terminate.
            if definitions.insert(reference.to_owned()) {
                walk(target, root, definitions);
            } else {
                assert!(
                    target.get("type").is_some()
                        || target.get("anyOf").is_some(),
                    "Recursive references must reach a typed or combinator definition"
                );
            }
            constrained = true;
        }
        if let Some(branches) = object.get("anyOf") {
            let branches = branches.as_array().expect("anyOf must be an array");
            assert!(!branches.is_empty(), "anyOf needs at least one branch");
            for branch in branches {
                walk(branch, root, definitions);
            }
            constrained = true;
        }
        if let Some(value) = object.get("type") {
            let types = match value {
                Value::String(kind) => vec![kind.as_str()],
                Value::Array(types) => types
                    .iter()
                    .map(|kind| {
                        kind.as_str().expect("Schema types are strings")
                    })
                    .collect(),
                _ => panic!("Schema type must be a string or type array"),
            };
            assert!(!types.is_empty(), "Schema type arrays cannot be empty");
            let mut distinct = std::collections::HashSet::new();
            for kind in &types {
                assert!(
                    matches!(
                        *kind,
                        "object"
                            | "array"
                            | "string"
                            | "integer"
                            | "number"
                            | "boolean"
                            | "null"
                    ) && distinct.insert(*kind),
                    "Unknown or duplicate schema type: {kind}"
                );
            }
            if types.contains(&"object") {
                assert_eq!(schema["additionalProperties"], false);
                let properties = schema["properties"]
                    .as_object()
                    .expect("Strict objects need properties");
                let required = schema["required"]
                    .as_array()
                    .expect("Strict objects need required fields");
                let required: std::collections::HashSet<_> = required
                    .iter()
                    .map(|name| {
                        name.as_str().expect("Required names are strings")
                    })
                    .collect();
                assert_eq!(
                    required.len(),
                    schema["required"].as_array().unwrap().len()
                );
                assert_eq!(required.len(), properties.len());
                for (name, child) in properties {
                    assert!(required.contains(name.as_str()));
                    walk(child, root, definitions);
                }
            }
            if types.contains(&"array") {
                let items =
                    object.get("items").expect("Strict arrays need items");
                walk(items, root, definitions);
            }
            constrained = true;
        }
        assert!(constrained, "Schema nodes need a type, anyOf or local ref");
        if let Some(defs) = object.get("$defs") {
            assert!(
                std::ptr::eq(schema, root),
                "Fixture schemas keep definitions at their root"
            );
            for (name, definition) in
                defs.as_object().expect("Definitions must be an object")
            {
                assert!(
                    !name.is_empty()
                        && !name.contains('/')
                        && !name.contains('~'),
                    "Fixture schema definitions use simple local names"
                );
                if definitions.insert(format!("#/$defs/{name}")) {
                    walk(definition, root, definitions);
                }
            }
        }
    }
    walk(schema, schema, &mut std::collections::HashSet::new());
}
#[async_trait]
impl DiscoveryPipelineProvider for PipelineProvider {
    fn paid_work_stopped(&self) -> bool {
        (self.mode == PipelineMode::BudgetStop
            && self.classifications.load(Ordering::Relaxed) > 0)
            || (self.mode == PipelineMode::BudgetStopToolResearch
                && self.researches.load(Ordering::Relaxed) > 0)
            || (self.mode == PipelineMode::WrongIdentityPaidStop
                && self.selection_turns.load(Ordering::Relaxed) > 0)
    }
    async fn chat(
        &self,
        request: DiscoveryChatTurnRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        self.chats.fetch_add(1, Ordering::Relaxed);
        assert!(options.cancellation_token.is_some());
        assert!(options.timeout.unwrap() <= Duration::from_secs(90));
        self.dispatched.notify_one();
        let local_schema =
            request.response_schema.clone().unwrap_or_else(|| {
                assert_eq!(request.stage, DiscoveryGenerationStage::Planning);
                assert!(!request.tools.is_empty());
                ferrex_core::query::discovery_logic::query_plan_json_schema()
            });
        if request.stage == DiscoveryGenerationStage::Planning {
            assert_eq!(
                request.response_schema.is_none(),
                !request.tools.is_empty()
            );
        }
        assert_strict_wire_schema(&local_schema);
        assert!(
            serde_json::to_vec(&request.messages).unwrap().len() <= 96 * 1024
        );
        // Every tool response must belong to a preceding retained assistant call.
        let mut calls = std::collections::HashSet::new();
        for message in &request.messages {
            if let Some(tools) = message["tool_calls"].as_array() {
                for call in tools {
                    calls.insert(call["id"].as_str().unwrap().to_owned());
                }
            }
            if message["role"] == "tool" {
                assert!(
                    calls.contains(message["tool_call_id"].as_str().unwrap())
                );
            }
        }
        match request.stage {
            DiscoveryGenerationStage::Planning => {
                let data: Value = serde_json::from_str(
                    request.messages[1]["content"].as_str().unwrap(),
                )
                .unwrap();
                if !request
                    .messages
                    .iter()
                    .any(|message| message["role"] == "tool")
                    && !request
                        .messages
                        .iter()
                        .any(|message| message["role"] == "assistant")
                {
                    self.planning_inputs.lock().unwrap().push(data.clone());
                }
                if self.mode == PipelineMode::PendingPlan {
                    return std::future::pending().await;
                }
                if self.mode == PipelineMode::EmptySemantics {
                    let content = serde_json::from_str(include_str!(
                        "fixtures/super-empty-semantic-plan.json"
                    ))
                    .unwrap();
                    let rejection = ferrex_core::domain::intelligence::IntelligenceJsonSchema::new(
                        "ferrex_query_plan",
                        local_schema,
                    )
                    .validate(&content)
                    .unwrap_err();
                    assert!(matches!(
                        rejection,
                        IntelligenceProviderError::SchemaViolation { .. }
                    ));
                    self.planning_schema_rejections
                        .lock()
                        .unwrap()
                        .push(rejection.to_intelligence_error().message);
                    return Ok(complete(content));
                }
                let mutation =
                    self.mutate_reference_after_planning.lock().unwrap().take();
                if let Some((pool, id)) = mutation {
                    sqlx::query("UPDATE movie_metadata SET overview='Changed during the first planning tool turn' WHERE movie_id=$1").bind(id.as_uuid()).execute(&pool).await.unwrap();
                    let call = DiscoveryToolCall {
                        id: "facets-after-reference-change".into(),
                        name: "catalog_facets".into(),
                        arguments: json!({}),
                    };
                    return Ok(DiscoveryChatTurnResponse {
                        message: json!({"role":"assistant","content":null,"tool_calls":[{"id":call.id,"type":"function","function":{"name":call.name,"arguments":"{}"}}]}),
                        content: None,
                        tool_calls: vec![call],
                        model_snapshot: "scripted-dated-20261005".into(),
                        response_model: "scripted".into(),
                        provider: "fixture".into(),
                        usage: json!({"total_tokens":10}),
                    });
                }
                let original: DiscoveryRequest =
                    serde_json::from_value(data["request"].clone()).unwrap();
                let explicit = original.filters.clone();
                let era = if original.prompt.contains("classic") {
                    let decade = original.prompt.contains("80s")
                        || original.prompt.contains("1980s");
                    let (start, end) =
                        if decade { (1980, 1989) } else { (1970, 1999) };
                    Some(ferrex_core::query::expression::compile_builder(&format!(
                        "eq('media_kind','movie') and between('release_year',{start},{end}) and eq('genre','Science Fiction')"
                    )).unwrap())
                } else {
                    None
                };
                if let Some(expression) = &era
                    && !request
                        .messages
                        .iter()
                        .filter(|message| message["role"] == "tool")
                        .filter_map(|message| {
                            serde_json::from_str::<Value>(
                                message["content"].as_str()?,
                            )
                            .ok()
                        })
                        .any(|result| {
                            result["expression"]
                                == serde_json::to_value(expression).unwrap()
                        })
                {
                    return Ok(tool_calls_response(vec![DiscoveryToolCall {
                        id: "preview-working-era".into(),
                        name: "expression_preview".into(),
                        arguments: json!({"expression":expression}),
                    }]));
                }
                let expression = if era.is_some() {
                    json!({"op":"all","expressions":[{"op":"filter","id":"working-era"},{"op":"criterion","id":"practical"}]})
                } else {
                    json!({"op":"criterion","id":"practical"})
                };
                Ok(complete(json!({
                    "version":3,"explicit_filters":wire_filters(&explicit),"hard_filters":wire_filters(&explicit),
                    "semantic_criteria":[{"id":"practical","question":"Does the supplied exact evidence support a practical-effects sensibility?",
                        "scope":"effects production for the requested work","positive_criteria":["practical-effects sensibility"],
                        "negative_criteria":[],"research_recipe":{"version":1,"question":"Does exact work evidence establish the requested criterion?","required_evidence":["Evidence of the requested quality in this work"],"scope":"this exact work","requires_external_evidence":!matches!(self.mode, PipelineMode::Normal | PipelineMode::WrongIdentityThenCorrect | PipelineMode::DuplicateThenCorrect | PipelineMode::UnknownReferenceThenCorrect | PipelineMode::InvalidJsonThenCorrect | PipelineMode::TaggedJsonThenCorrect | PipelineMode::TaggedSchemaThenCorrect | PipelineMode::RepeatRetainedKeep),"shared_targets":self.shared_targets.lock().unwrap().clone(),"obvious_gap_fields":[]},"required_fields":["description"]}],
                    "assumptions":if era.is_some() {json!([{"id":"working-era","interpretation":"Editable movie-era interpretation with an executable branch predicate"}])} else {json!([])},
                    "recognized_clauses":[],"conflicts":[],
                    "logic":{"result_limit":original.target_count,
                        "deterministic_filters":era.iter().map(|expression|json!({"id":"working-era","expression":expression})).collect::<Vec<_>>(),
                        "expression":expression,
                        "clause_mappings":[{"clause":original.prompt,"filter_ids":if era.is_some() {vec!["working-era"]} else {vec![]},"criterion_ids":["practical"]}],
                        "classification_disposition":if era.is_some() {"mixed"} else {"semantic"}}
                })))
            }
            DiscoveryGenerationStage::Selection => {
                let turn = self.selection_turns.fetch_add(1, Ordering::Relaxed);
                self.selection_inputs.lock().unwrap().push(request.clone());
                if self.mode == PipelineMode::PendingFinal {
                    return std::future::pending().await;
                }
                if turn == 0 {
                    match self.mode {
                        PipelineMode::TaggedJsonThenCorrect => return Err(IntelligenceProviderError::MalformedOutput {
                            message: format!("{}invalid_json",ferrex_core::infra::intelligence::DISCOVERY_FINAL_RESULT_ERROR_PREFIX),
                        }),
                        PipelineMode::TaggedSchemaThenCorrect => return Err(IntelligenceProviderError::SchemaViolation {
                            path:"$".into(),message:format!("{}schema_violation",ferrex_core::infra::intelligence::DISCOVERY_FINAL_RESULT_ERROR_PREFIX),
                        }),
                        PipelineMode::UntaggedToolSchema => return Err(IntelligenceProviderError::SchemaViolation {
                            path:"$.references".into(),message:"tool argument schema violation".into(),
                        }),
                        _ => {},
                    }
                }
                if let Some(batch) =
                    latest_completed_tool_batch(&request.messages)
                {
                    self.completed_tool_batches.lock().unwrap().push(batch);
                }
                let seed: Value = serde_json::from_str(
                    request.messages[1]["content"].as_str().unwrap(),
                )
                .unwrap();
                let initial = seed["initial_candidates"].as_array().unwrap();
                let reference = |index: usize| {
                    initial[index]["evidence"]["reference"]
                        .as_str()
                        .unwrap()
                        .to_owned()
                };
                let calls = match self.mode {
                    PipelineMode::EvidenceRead if request.messages.len() == 2 => initial.iter().enumerate().map(|(i, row)| DiscoveryToolCall { id:format!("stored-evidence-{i}"), name:"candidate_evidence".into(), arguments:json!({"reference":row["evidence"]["reference"]}) }).collect::<Vec<_>>(),
                    PipelineMode::EvidenceUnread if request.messages.len() == 2 => initial.chunks(8).enumerate().map(|(i, rows)| DiscoveryToolCall { id:format!("catalog-only-{i}"), name:"candidate_details".into(), arguments:json!({"references":rows.iter().map(|c|c["evidence"]["reference"].clone()).collect::<Vec<_>>()}) }).collect::<Vec<_>>(),
                    PipelineMode::LongToolWalk | PipelineMode::ToolBatchBoundary
                        if turn < if self.mode == PipelineMode::LongToolWalk { 30 } else { 64 } => (0..4).map(|index| DiscoveryToolCall {
                        id: format!("page-batch-{turn}-{index}"),
                        name: "candidate_page".into(),
                        arguments: json!({"offset":turn * 4 + index,"limit":1}),
                    }).collect::<Vec<_>>(),
                    PipelineMode::ParallelResearch if turn < 2 => (0..4).map(|index| DiscoveryToolCall {
                        id: format!("research-batch-{turn}-{index}"),
                        name: "candidate_evidence".into(),
                        arguments: json!({"reference":reference(turn * 4 + index)}),
                    }).collect(),
                    PipelineMode::OverlappingResearch if turn == 0 => vec![
                        DiscoveryToolCall { id: "same-research-a".into(), name: "candidate_evidence".into(), arguments:json!({"reference":reference(0)}) },
                        DiscoveryToolCall { id: "same-details".into(), name: "candidate_details".into(), arguments:json!({"references":[reference(0)]}) },
                        DiscoveryToolCall { id: "same-research-b".into(), name: "candidate_evidence".into(), arguments:json!({"reference":reference(0)}) },
                        DiscoveryToolCall { id: "same-page".into(), name: "candidate_page".into(), arguments:json!({"offset":0,"limit":1}) },
                    ],
                    PipelineMode::InvalidToolBatch => vec![
                        DiscoveryToolCall { id:"valid-research-first".into(),name:"candidate_evidence".into(),arguments:json!({"reference":reference(0)}) },
                        DiscoveryToolCall { id:"outside-snapshot-details".into(),name:"candidate_details".into(),arguments:json!({"references":["outside-server-snapshot"]}) },
                        DiscoveryToolCall { id:"valid-research-second".into(),name:"candidate_evidence".into(),arguments:json!({"reference":reference(1)}) },
                        DiscoveryToolCall { id:"valid-page".into(),name:"candidate_page".into(),arguments:json!({"offset":0,"limit":1}) },
                    ],
                    PipelineMode::MissingParallelResearchRoute if turn < 2 => (0..4).map(|index| DiscoveryToolCall {
                        id:format!("queued-route-{turn}-{index}"), name:"candidate_evidence".into(), arguments:json!({"reference":reference(index)}),
                    }).collect(),
                    PipelineMode::MissingResearchRoute
                    | PipelineMode::MissingToolResearchRoute if turn < 2 => vec![DiscoveryToolCall {
                        id:format!("missing-route-{turn}"), name:"candidate_evidence".into(), arguments:json!({"reference":reference(0)}),
                    }],
                    PipelineMode::UnavailableToolResearch
                    | PipelineMode::UnavailableToolClassifier
                    | PipelineMode::CancelledToolResearch
                    | PipelineMode::BudgetStopToolResearch if turn == 0 => vec![DiscoveryToolCall {
                        id:"fallible-research".into(), name:"candidate_evidence".into(), arguments:json!({"reference":reference(0)}),
                    }],
                    _ => Vec::new(),
                };
                if !calls.is_empty() {
                    return Ok(tool_calls_response(calls));
                }
                if self.mode == PipelineMode::ToolBatchBoundary {
                    assert!(
                        request.tools.is_empty(),
                        "The boundary dispatch must let the model finalize without further tools"
                    );
                }
                if self.mode == PipelineMode::PageAfter256 && turn < 3 {
                    let call = DiscoveryToolCall {
                        id: format!("later-page-{turn}"),
                        name: "candidate_page".into(),
                        arguments: json!({"offset":256,"limit":32}),
                    };
                    return Ok(DiscoveryChatTurnResponse {
                        message: json!({"role":"assistant","content":null,"tool_calls":[{"id":call.id,"type":"function","function":{"name":call.name,"arguments":call.arguments.to_string()}}]}),
                        content: None,
                        tool_calls: vec![call],
                        model_snapshot: "scripted-dated-20261005".into(),
                        response_model: "scripted".into(),
                        provider: "fixture".into(),
                        usage: json!({"total_tokens":10}),
                    });
                }
                let data: Value = request
                    .messages
                    .iter()
                    .rev()
                    .filter_map(|m| m["content"].as_str())
                    .filter_map(|s| serde_json::from_str::<Value>(s).ok())
                    .find(|v| {
                        v["candidates"].is_array()
                            || v["initial_candidates"].is_array()
                    })
                    .unwrap();
                let combined;
                let candidates = if matches!(
                    self.mode,
                    PipelineMode::EvidenceRead
                        | PipelineMode::LongToolWalk
                        | PipelineMode::ToolBatchBoundary
                        | PipelineMode::ParallelResearch
                        | PipelineMode::OverlappingResearch
                        | PipelineMode::UnavailableToolResearch
                        | PipelineMode::MissingResearchRoute
                        | PipelineMode::MissingToolResearchRoute
                        | PipelineMode::MissingParallelResearchRoute
                        | PipelineMode::UnavailableToolClassifier
                        | PipelineMode::CancelledToolResearch
                        | PipelineMode::BudgetStopToolResearch
                ) {
                    combined = selection_candidates(&request.messages);
                    &combined
                } else {
                    data["candidates"]
                        .as_array()
                        .or_else(|| data["initial_candidates"].as_array())
                        .unwrap()
                };
                let count=request.response_schema.as_ref().unwrap()["properties"]["items"]["maxItems"].as_u64().unwrap() as usize;
                let mut items:Vec<_>=candidates.iter().take(count).map(|c|json!({"reference":c["evidence"]["reference"],"identity":c["evidence"]["identity"],"evidence_fields":["year","genres"],"rationale":fixture_rationale(&c["evidence"]["identity"]["title"])})).collect();
                if matches!(
                    self.mode,
                    PipelineMode::EvidenceRead | PipelineMode::EvidenceUnread
                ) {
                    for (item, candidate) in
                        items.iter_mut().zip(candidates.iter())
                    {
                        item["evidence_handles"] = json!(
                            candidate["evidence_handles"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .map(|h| h["handle"].clone())
                                .collect::<Vec<_>>()
                        );
                    }
                }
                if (matches!(
                    self.mode,
                    PipelineMode::WrongIdentity
                        | PipelineMode::WrongIdentityPaidStop
                ) || (self.mode == PipelineMode::WrongIdentityThenCorrect
                    && turn == 0))
                    && !items.is_empty()
                {
                    items[0]["identity"]["year"] = json!(1901);
                }
                if self.mode == PipelineMode::DuplicateThenCorrect
                    && turn == 0
                    && items.len() > 1
                {
                    items[1] = items[0].clone();
                }
                if self.mode == PipelineMode::UnknownReferenceThenCorrect
                    && turn == 0
                    && !items.is_empty()
                {
                    items[0]["reference"] =
                        json!("outside-the-supplied-snapshot");
                }
                if self.mode == PipelineMode::RepeatRetainedKeep
                    && !items.is_empty()
                {
                    let kept = serde_json::from_value::<MediaID>(
                        seed["already_selected_media_ids"][0].clone(),
                    )
                    .unwrap();
                    let evidence = &candidates[0]["evidence"];
                    let kind = if matches!(kept, MediaID::Movie(_)) {
                        "movie"
                    } else {
                        "series"
                    };
                    let prefix = evidence["reference"]
                        .as_str()
                        .unwrap()
                        .split('.')
                        .next()
                        .unwrap();
                    items[0]["reference"] =
                        json!(format!("{prefix}.{kind}.{}", kept.as_uuid()));
                }
                if self.mode == PipelineMode::BadCitations {
                    for item in &mut items {
                        item["evidence_fields"] =
                            json!({"invented":"advisory-only"});
                    }
                }
                if self.mode == PipelineMode::BadRationales {
                    for item in &mut items {
                        let annotation = match self
                            .rationale_annotations
                            .fetch_add(1, Ordering::Relaxed)
                        {
                            0 => Some(json!("界".repeat(640))),
                            1 => None,
                            2 => Some(Value::Null),
                            3 => Some(json!(true)),
                            4 => Some(json!({"untrusted":"not text"})),
                            5 => Some(json!("")),
                            6 => Some(json!("  ")),
                            _ => Some(json!("界".repeat(641))),
                        };
                        match annotation {
                            Some(value) => item["rationale"] = value,
                            None => {
                                item.as_object_mut()
                                    .unwrap()
                                    .remove("rationale");
                            }
                        }
                    }
                }
                let revoke = self.revoke_after_selection.lock().unwrap().take();
                if let Some((pool, owner)) = revoke {
                    sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1").bind(owner).execute(&pool).await.unwrap();
                }
                let mutation =
                    self.mutate_before_correction.lock().unwrap().take();
                if let Some((pool, id)) = mutation {
                    let id = match id {
                        Some(id) => id,
                        None => MediaID::Movie(MovieID(sqlx::query_scalar::<_, Uuid>("SELECT id FROM movie_references WHERE title=$1")
                            .bind(initial[0]["evidence"]["identity"]["title"].as_str().unwrap())
                            .fetch_one(&pool).await.unwrap())),
                    };
                    sqlx::query("UPDATE movie_metadata SET overview='Catalog changed before a correction' WHERE movie_id=$1").bind(id.as_uuid()).execute(&pool).await.unwrap();
                }
                if self.mode == PipelineMode::InvalidJsonThenCorrect
                    && turn == 0
                {
                    let mut response = complete(json!({"items":items}));
                    response.content = Some("{invalid-final-json".into());
                    response.message["content"] = json!(response.content);
                    return Ok(response);
                }
                Ok(complete(json!({"items":items})))
            }
        }
    }
    async fn classify(
        &self,
        request: DiscoveryClassificationRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        self.classifications.fetch_add(1, Ordering::Relaxed);
        if self.mode == PipelineMode::PendingClassifier {
            return std::future::pending().await;
        }
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(active, Ordering::SeqCst);
        tokio::task::yield_now().await;
        self.active.fetch_sub(1, Ordering::SeqCst);
        if self.mode == PipelineMode::BudgetStop {
            return Err(IntelligenceProviderError::ProviderStatus {
                status: 402,
                message: "shared fixture budget exhausted".into(),
            });
        }
        if self.mode == PipelineMode::UnavailableClassifier
            || (self.mode == PipelineMode::UnavailableToolClassifier
                && self.selection_turns.load(Ordering::Relaxed) > 0)
        {
            return Err(IntelligenceProviderError::Unavailable {
                message: "fixture classifier unavailable".into(),
            });
        }
        let insufficient = matches!(
            self.mode,
            PipelineMode::MissingEvidence
                | PipelineMode::UnavailableResearch
                | PipelineMode::MissingResearchRoute
                | PipelineMode::UnavailableToolClassifier
        );
        let criteria = request
            .criteria
            .iter()
            .map(|c| DiscoveryCriterionJudgment {
                criterion_id: c.id.clone(),
                match_probability: if insufficient { None } else { Some(0.7) },
                evidence_sufficiency_probability: Some(if insufficient {
                    0.1
                } else {
                    0.9
                }),
                match_missing: if insufficient {
                    DiscoveryMissingValueStatus::Omitted
                } else {
                    DiscoveryMissingValueStatus::Present
                },
                evidence_missing: DiscoveryMissingValueStatus::Present,
                raw: json!({"independent":true}),
            })
            .collect();
        Ok(DiscoveryClassificationResponse {
            identity: request.identity,
            query_plan_version: request.query_plan_version,
            rubric_revision: request.rubric_revision,
            evidence_hash: request.evidence_hash,
            model_snapshot: "typesafe/jev-1.13-20260917".into(),
            match_probability: Some(0.7),
            evidence_sufficient: Some(true),
            evidence_sufficiency_probability: Some(0.9),
            match_missing: DiscoveryMissingValueStatus::Present,
            evidence_missing: DiscoveryMissingValueStatus::Present,
            criteria,
            raw: json!({"match_probability":0.7}),
            usage: json!({"total_tokens":10}),
            calibrated: false,
        })
    }
    async fn research(
        &self,
        request: DiscoveryResearchRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
        let index = self.researches.fetch_add(1, Ordering::Relaxed);
        assert!(request.evidence_hash.starts_with("v1:"));
        assert_eq!(request.evidence_hash.len(), 67);
        self.research_inputs
            .lock()
            .unwrap()
            .push((request.identity.clone(), request.evidence_hash.clone()));
        let revoke = self.revoke_during_research.lock().unwrap().take();
        if let Some((pool, owner)) = revoke {
            sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1").bind(owner).execute(&pool).await.unwrap();
        }
        if matches!(
            self.mode,
            PipelineMode::UnavailableResearch
                | PipelineMode::UnavailableToolResearch
        ) {
            return Err(IntelligenceProviderError::Unavailable {
                message: "fixture research unavailable".into(),
            });
        }
        if matches!(
            self.mode,
            PipelineMode::MissingResearchRoute
                | PipelineMode::MissingToolResearchRoute
                | PipelineMode::MissingParallelResearchRoute
        ) {
            return Err(IntelligenceProviderError::ProviderStatus {
                status: 404,
                message: "router rejected bounded discovery request".into(),
            });
        }
        if self.mode == PipelineMode::CancelledToolResearch {
            return Err(IntelligenceProviderError::Cancelled {
                message: "fixture research cancelled".into(),
            });
        }
        if self.mode == PipelineMode::BudgetStopToolResearch {
            return Err(IntelligenceProviderError::ProviderStatus {
                status: 402,
                message: "fixture shared budget exhausted during tool research"
                    .into(),
            });
        }
        let researched = matches!(
            self.mode,
            PipelineMode::EvidenceRead
                | PipelineMode::EvidenceUnread
                | PipelineMode::SharedEvidence
                | PipelineMode::ParallelResearch
                | PipelineMode::OverlappingResearch
                | PipelineMode::UnavailableToolClassifier
        );
        if researched {
            let active =
                self.research_active.fetch_add(1, Ordering::SeqCst) + 1;
            self.research_peak.fetch_max(active, Ordering::SeqCst);
            if index < 4 {
                if let Some(barrier) = &self.research_barrier {
                    barrier.wait().await;
                }
            }
            tokio::task::yield_now().await;
            self.research_active.fetch_sub(1, Ordering::SeqCst);
        }
        let sources = if researched {
            vec![DiscoverySourceExcerpt {
            url:format!("https://fixture.invalid/evidence/{index}"),
            excerpt:"Identity-bound fixture production note supports practical effects.".into(),
            retrieved_at:"2026-10-06T03:00:00Z".into(),
        }]
        } else {
            Vec::new()
        };
        Ok(DiscoveryResearchResponse {
            identity: request.identity,
            evidence_hash: request.evidence_hash,
            sources,
            model_snapshot: "fixture-research-20261005".into(),
            usage: json!({"total_tokens":10}),
            cached: false,
        })
    }
}
fn pipeline_manager(
    pool: &PgPool,
    provider: Arc<PipelineProvider>,
) -> Arc<IntelligenceRunManager> {
    pipeline_manager_with_timeout(pool, provider, Duration::from_secs(60))
}
fn pipeline_manager_with_timeout(
    pool: &PgPool,
    provider: Arc<PipelineProvider>,
    provider_timeout: Duration,
) -> Arc<IntelligenceRunManager> {
    Arc::new(
        IntelligenceRunManager::from_repositories(
            IntelligenceRunManagerConfig {
                enabled: true,
                provider_name: "openrouter".into(),
                default_model: Some(NEMOTRON_MODEL.into()),
                total_timeout: Duration::from_secs(120),
                model_timeout: provider_timeout,
                ..Default::default()
            },
            Arc::new(PostgresIntelligenceRepository::new(pool.clone())),
            Arc::new(PostgresQueryRepository::new(pool.clone())),
            ScriptedProvider::new(Vec::new()),
        )
        .with_discovery_pipeline_provider(provider),
    )
}
async fn run_pipeline(
    f: &Fixture,
    runtime: &IntelligenceRunManager,
    request: DiscoveryRequest,
) -> DiscoveryProposal {
    let run = runtime
        .prepare_discovery(
            f.corpus.clone(),
            request,
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap();
    runtime.execute_discovery(run).await.unwrap()
}
async fn assert_safe_interrupted_partial(
    f: &Fixture,
    proposal_id: Uuid,
    evaluated_count: usize,
    expected_failure_kind: DiscoveryFailureKind,
) {
    // The captured grant is used only to inspect the historical audit record.
    // Revoked access must separately fail with a freshly resolved authority.
    let record = f.repository.read(&f.corpus, proposal_id).await.unwrap();
    assert_eq!(record.status, ProposalStatus::Failed);
    let failure = record
        .failure
        .as_ref()
        .expect("Interrupted attempt retains its typed failure");
    assert_eq!(failure.kind, expected_failure_kind);
    assert_eq!(failure.stage, DiscoveryFailureStage::Execution);
    assert!(!failure.retryable);
    assert_eq!(failure.details, DiscoveryFailureDetails::default());
    let expected = DiscoveryFailure::new(
        expected_failure_kind,
        DiscoveryFailureStage::Execution,
        false,
        Default::default(),
    );
    assert_eq!(record.error.as_deref(), Some(expected.to_string().as_str()));
    assert_eq!(record.error.as_deref(), Some(failure.to_string().as_str()));
    let proposal = record.proposal.unwrap();
    assert_eq!(proposal.selection_contract_version, Some(4));
    assert!(proposal.choices.is_empty());
    assert!(proposal.candidates.is_empty());
    assert!(proposal.can_continue_evaluation());
    let evaluation = proposal.evaluation.as_ref().unwrap();
    assert!(!evaluation.complete);
    assert_eq!(evaluation.evaluated_count, evaluated_count);
    assert_eq!(
        evaluation.partial_reason.as_deref(),
        Some("Interrupted evaluation; Continue reuses persisted progress")
    );
    assert_eq!(
        evaluation.query_plan_revision,
        ferrex_core::application::lab_selection::canonical_hash(
            proposal.query_plan.as_ref().unwrap()
        )
        .unwrap()
    );
    let rows = f
        .repository
        .evaluated_window(
            proposal_id,
            0,
            evaluated_count,
            DiscoveryConsideredSort::Relevance,
        )
        .await
        .unwrap();
    assert_eq!(rows.len(), evaluated_count);
    assert!(rows.iter().all(|row| !row.selected));
    for row in rows {
        assert_eq!(
            row.evidence_hash,
            ferrex_core::application::lab_selection::canonical_hash(
                &row.evidence
            )
            .unwrap()
        );
    }
}
async fn assert_fresh_authority_rejects(f: &Fixture, proposal_id: Uuid) {
    let fresh = f.access.resolve_corpus(f.owner).await.unwrap();
    assert_ne!(fresh.policy_revision(), f.corpus.policy_revision());
    assert!(matches!(
        f.repository.read(&fresh, proposal_id).await,
        Err(ferrex_core::error::MediaError::Conflict(_))
    ));
    assert!(matches!(
        f.repository
            .considered_page(&fresh, proposal_id, Default::default())
            .await,
        Err(ferrex_core::error::MediaError::Conflict(_))
    ));
}
fn configure_pipeline(f: &mut Fixture, count: usize, classifier: bool) {
    f.request.pipeline = DiscoveryPipelineOptions {
        classifier_enabled: classifier,
        ..Default::default()
    };
    f.request.prompt = "Films with a practical-effects sensibility".into();
    f.request.target_count = count;
    f.request.reference_media_ids.clear();
    f.request.pinned_media_ids.clear();
    f.request.filters = HardFilters {
        media_kinds: vec![ferrex_core::api::types::lab::MediaKind::Movie],
        ..Default::default()
    };
}

async fn compact_fixture_evidence(pool: &PgPool, f: &mut Fixture) {
    sqlx::query("UPDATE movie_metadata SET overview='Compact identity-bound catalog evidence.' WHERE library_id=$1")
        .bind(f.request.library_ids[0].0).execute(pool).await.unwrap();
    f.corpus = f.access.resolve_corpus(f.owner).await.unwrap();
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn runtime_fatal_fix_selector_finishes_after_thirty_batches_and_at_the_chunk_boundary(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 400).await;
    configure_pipeline(&mut f, 4, true);
    compact_fixture_evidence(&pool, &mut f).await;
    for (mode, batches) in [
        (PipelineMode::LongToolWalk, 30),
        (PipelineMode::ToolBatchBoundary, 64),
    ] {
        let provider = PipelineProvider::new(mode);
        let runtime = pipeline_manager(&pool, provider.clone());
        let mut request = f.request.clone();
        request.request_id = Uuid::new_v4();
        let proposal = tokio::time::timeout(
            Duration::from_secs(20),
            run_pipeline(&f, &runtime, request),
        )
        .await
        .expect(
            "Finite four-call batches must leave a final no-tools response",
        );
        assert_eq!(proposal.choices.len(), 4);
        assert!(proposal.evaluation.as_ref().unwrap().complete);
        assert_eq!(
            provider.selection_turns.load(Ordering::Relaxed),
            batches + 1
        );
        assert_eq!(provider.chats.load(Ordering::Relaxed), batches + 2);
        let completed = provider.completed_tool_batches.lock().unwrap();
        assert_eq!(completed.len(), batches);
        assert!(completed.iter().all(|batch| batch.len() == 4));
        assert_eq!(provider.researches.load(Ordering::Relaxed), 64);
        assert_eq!(provider.classifications.load(Ordering::Relaxed), 400);
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn runtime_fatal_fix_parallel_tool_batches_join_before_dispatch_and_share_the_research_budget(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 12).await;
    configure_pipeline(&mut f, 8, false);
    compact_fixture_evidence(&pool, &mut f).await;
    let provider = PipelineProvider::new(PipelineMode::ParallelResearch);
    let runtime = pipeline_manager(&pool, provider.clone());
    let proposal = tokio::time::timeout(
        Duration::from_secs(10),
        run_pipeline(&f, &runtime, f.request.clone()),
    ).await.expect("Four independent research tools must run concurrently and rejoin as one batch");
    assert!(
        proposal.choices.is_empty(),
        "Research without criterion classification cannot promote unknown matches"
    );
    assert_eq!(provider.selection_turns.load(Ordering::Relaxed), 4);
    assert_eq!(provider.research_peak.load(Ordering::Relaxed), 4);
    assert_eq!(provider.researches.load(Ordering::Relaxed), 8);
    let completed = provider.completed_tool_batches.lock().unwrap();
    assert_eq!(completed.len(), 2);
    assert!(completed.iter().all(|batch| batch.len() == 4));
    drop(completed);
    let inputs = provider.research_inputs.lock().unwrap();
    assert_eq!(
        inputs
            .iter()
            .map(|(identity, _)| identity)
            .collect::<std::collections::HashSet<_>>()
            .len(),
        8
    );
    drop(inputs);
    let records = f
        .repository
        .evaluated_window(
            proposal.id,
            0,
            96,
            DiscoveryConsideredSort::Relevance,
        )
        .await
        .unwrap();
    assert_eq!(
        records
            .iter()
            .filter(|row| row
                .evidence
                .details
                .as_ref()
                .is_some_and(|details| !details.research_sources.is_empty()))
            .count(),
        8
    );
    for row in &records {
        assert_eq!(
            row.evidence_hash,
            ferrex_core::application::lab_selection::canonical_hash(
                &row.evidence
            )
            .unwrap()
        );
    }
    assert!(
        proposal
            .choices
            .iter()
            .all(|choice| choice.uncertain == Some(true))
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn runtime_fatal_fix_overlapping_research_and_details_return_one_latest_evidence_binding(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 8).await;
    configure_pipeline(&mut f, 1, false);
    compact_fixture_evidence(&pool, &mut f).await;
    let provider = PipelineProvider::new(PipelineMode::OverlappingResearch);
    let runtime = pipeline_manager(&pool, provider.clone());
    let proposal = run_pipeline(&f, &runtime, f.request.clone()).await;
    assert!(proposal.choices.is_empty());
    assert_eq!(provider.researches.load(Ordering::Relaxed), 1);
    assert_eq!(provider.selection_turns.load(Ordering::Relaxed), 9);
    let record = f
        .repository
        .evaluated_window(
            proposal.id,
            0,
            96,
            DiscoveryConsideredSort::Relevance,
        )
        .await
        .unwrap()
        .into_iter()
        .find(|row| {
            row.evidence
                .details
                .as_ref()
                .is_some_and(|details| !details.research_sources.is_empty())
        })
        .unwrap();
    let researched_from = provider.research_inputs.lock().unwrap()[0].1.clone();
    assert_ne!(record.evidence_hash, researched_from);
    assert_eq!(
        record.evidence_hash,
        ferrex_core::application::lab_selection::canonical_hash(
            &record.evidence
        )
        .unwrap()
    );
    assert_eq!(
        record
            .evidence
            .details
            .as_ref()
            .unwrap()
            .research_sources
            .len(),
        1
    );
    let batches = provider.completed_tool_batches.lock().unwrap();
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].len(), 4);
    for result in &batches[0] {
        let data: Value =
            serde_json::from_str(result["content"].as_str().unwrap()).unwrap();
        let candidates = data["candidates"].as_array().unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0]["evidence_hash"], record.evidence_hash);
        assert_eq!(
            candidates[0]["evidence"]["media_id"],
            json!(record.evidence.metadata.media_id)
        );
        assert_eq!(
            candidates[0]["evidence"]["details"]["research_sources"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn tool_evidence_failures_keep_current_unknown_candidates_reviewable(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 6).await;
    for mode in [
        PipelineMode::UnavailableToolResearch,
        PipelineMode::UnavailableToolClassifier,
    ] {
        configure_pipeline(
            &mut f,
            1,
            mode == PipelineMode::UnavailableToolClassifier,
        );
        f.request.request_id = Uuid::new_v4();
        let provider = PipelineProvider::new(mode);
        let runtime = pipeline_manager(&pool, provider.clone());
        let proposal = run_pipeline(&f, &runtime, f.request.clone()).await;
        let batches = provider.completed_tool_batches.lock().unwrap().clone();
        let data: Value =
            serde_json::from_str(batches[0][0]["content"].as_str().unwrap())
                .unwrap();
        let researched_id: MediaID = serde_json::from_value(
            data["candidates"][0]["evidence"]["media_id"].clone(),
        )
        .unwrap();
        assert!(
            !proposal
                .choices
                .iter()
                .any(|choice| choice.media_id == researched_id)
        );
        let record = f
            .repository
            .evaluated_for_ids(proposal.id, &[researched_id])
            .await
            .unwrap()
            .remove(0);
        assert!(record.uncertain);
        assert!(
            record.judgment.is_none(),
            "A failed reclassification cannot retain a judgment for earlier evidence"
        );
        assert_eq!(
            record.evidence_hash,
            ferrex_core::application::lab_selection::canonical_hash(
                &record.evidence
            )
            .unwrap()
        );
        if mode == PipelineMode::UnavailableToolClassifier {
            // Initial insufficient evidence causes a fresh additional-source
            // lookup, rather than an unchanged cache hit that needs no Jev call.
            assert_eq!(provider.researches.load(Ordering::Relaxed), 7);
            assert_eq!(provider.classifications.load(Ordering::Relaxed), 7);
            assert_eq!(record.judgment_history.len(), 1);
            assert_ne!(
                record.judgment_history[0].evidence_hash,
                record.evidence_hash
            );
        }
        let before_review = provider.calls();
        let page = f
            .repository
            .considered_page(&f.corpus, proposal.id, Default::default())
            .await
            .unwrap();
        assert_eq!(page.total, 6);
        assert_eq!(provider.calls(), before_review);
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn research_route_404_stops_dispatch_and_keeps_unknown_candidates_considered(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 6).await;
    compact_fixture_evidence(&pool, &mut f).await;
    for mode in [
        PipelineMode::MissingResearchRoute,
        PipelineMode::MissingToolResearchRoute,
        PipelineMode::MissingParallelResearchRoute,
    ] {
        let count = if mode == PipelineMode::MissingParallelResearchRoute {
            4
        } else {
            1
        };
        configure_pipeline(
            &mut f,
            count,
            mode == PipelineMode::MissingResearchRoute,
        );
        f.request.request_id = Uuid::new_v4();
        let provider = PipelineProvider::new(mode);
        let runtime = pipeline_manager(&pool, provider.clone());
        let proposal = run_pipeline(&f, &runtime, f.request.clone()).await;
        assert!(
            proposal.choices.is_empty(),
            "A missing research route cannot turn unknown criterion support into primary matches"
        );
        assert!(
            proposal
                .choices
                .iter()
                .all(|choice| choice.uncertain == Some(true))
        );
        assert_eq!(
            provider.researches.load(Ordering::Relaxed),
            1,
            "A 404 must disable subsequent research dispatches in this run"
        );
        assert_eq!(
            provider.selection_turns.load(Ordering::Relaxed),
            if count == 4 { 4 } else { 8 }
        );
        let evaluation = proposal.evaluation.as_ref().unwrap();
        assert!(!evaluation.complete);
        assert_eq!(
            evaluation.partial_reason.as_deref(),
            Some(
                "Web research is unavailable; picks use available catalog evidence and uncertainty labels."
            )
        );
        let batches = provider.completed_tool_batches.lock().unwrap();
        assert_eq!(batches.len(), 2);
        for batch in batches.iter() {
            assert_eq!(batch.len(), count);
            let reply: Value =
                serde_json::from_str(batch[0]["content"].as_str().unwrap())
                    .unwrap();
            assert!(reply.to_string().contains("Web research is unavailable"));
        }
        drop(batches);
        let before_review = provider.calls();
        let page = f
            .repository
            .considered_page(&f.corpus, proposal.id, Default::default())
            .await
            .unwrap();
        assert_eq!(page.total, 6);
        assert!(page.items.iter().all(|item| item.uncertain));
        assert_eq!(provider.calls(), before_review);
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn runtime_fatal_fix_tool_research_cancellation_revocation_and_paid_stop_do_not_become_ordinary_failures(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 6).await;
    configure_pipeline(&mut f, 1, false);
    for (mode, revoke) in [
        (PipelineMode::CancelledToolResearch, false),
        (PipelineMode::BudgetStopToolResearch, false),
        (PipelineMode::UnavailableToolResearch, true),
    ] {
        let provider = PipelineProvider::new(mode);
        if revoke {
            *provider.revoke_during_research.lock().unwrap() =
                Some((pool.clone(), f.owner));
        }
        let runtime = pipeline_manager(&pool, provider.clone());
        let mut request = f.request.clone();
        request.request_id = Uuid::new_v4();
        let prepared = runtime
            .prepare_discovery(
                f.corpus.clone(),
                request,
                f.repository.clone(),
                f.access.clone(),
                None,
                false,
            )
            .await
            .unwrap();
        let proposal_id = prepared.proposal_id;
        let result = runtime.execute_discovery(prepared).await;
        assert_eq!(provider.selection_turns.load(Ordering::Relaxed), 1);
        assert_eq!(provider.researches.load(Ordering::Relaxed), 1);
        if mode == PipelineMode::BudgetStopToolResearch {
            let proposal = result.unwrap();
            assert!(proposal.choices.is_empty());
            assert!(!proposal.evaluation.as_ref().unwrap().complete);
            assert!(
                proposal
                    .evaluation
                    .as_ref()
                    .unwrap()
                    .partial_reason
                    .is_some()
            );
        } else {
            let error = result.unwrap_err();
            assert!(matches!(
                &error,
                ferrex_core::error::MediaError::Cancelled(_)
                    | ferrex_core::error::MediaError::Conflict(_)
            ));
            let before_read = provider.calls();
            assert_safe_interrupted_partial(
                &f,
                proposal_id,
                6,
                if revoke {
                    DiscoveryFailureKind::AccessChanged
                } else {
                    DiscoveryFailureKind::Cancelled
                },
            )
            .await;
            if revoke {
                assert_fresh_authority_rejects(&f, proposal_id).await;
            }
            assert_eq!(provider.calls(), before_read);
        }
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn runtime_fatal_fix_entire_tool_batch_is_validated_before_any_research_dispatch(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 6).await;
    configure_pipeline(&mut f, 2, false);
    compact_fixture_evidence(&pool, &mut f).await;
    let provider = PipelineProvider::new(PipelineMode::InvalidToolBatch);
    let runtime = pipeline_manager(&pool, provider.clone());
    let proposal = run_pipeline(&f, &runtime, f.request.clone()).await;
    assert!(proposal.choices.is_empty());
    assert_eq!(provider.researches.load(Ordering::Relaxed), 0);
    assert_eq!(provider.selection_turns.load(Ordering::Relaxed), 3);
    assert_eq!(proposal.evaluation.as_ref().unwrap().evaluated_count, 6);
    assert!(!proposal.evaluation.as_ref().unwrap().complete);
    let inputs = provider.selection_inputs.lock().unwrap();
    for (index, input) in inputs.iter().enumerate() {
        let reports: Vec<_> = input
            .messages
            .iter()
            .filter(|message| message["role"] == "tool")
            .filter_map(|message| {
                serde_json::from_str::<Value>(message["content"].as_str()?).ok()
            })
            .filter(|report| {
                report["category"] == "candidate_argument_validation"
            })
            .collect();
        assert_eq!(reports.len(), index * 4);
        for (report_index, report) in reports.iter().enumerate() {
            assert_eq!(report["attempt"], report_index / 4 + 1);
            assert_eq!(report["batch_dispatched"], false);
        }
    }
    drop(inputs);
    let rows = f
        .repository
        .evaluated_window(proposal.id, 0, 6, DiscoveryConsideredSort::Relevance)
        .await
        .unwrap();
    assert_eq!(rows.len(), 6);
    assert!(
        rows.iter().all(|row| row.uncertain
            && row.judgment.is_none()
            && !row.selected)
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn observed_super_plan_with_omitted_semantics_stops_before_evaluation_and_preserves_parent(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 6).await;
    configure_pipeline(&mut f, 3, true);
    let parent_runtime =
        pipeline_manager(&pool, PipelineProvider::new(PipelineMode::Normal));
    let parent = run_pipeline(&f, &parent_runtime, f.request.clone()).await;
    assert_eq!(parent.choices.len(), 3);
    let original = f
        .repository
        .operation_for_proposal(&f.corpus, parent.id)
        .await
        .unwrap();
    let parent_revision = original.proposal_revision.unwrap();

    for refinement in [false, true] {
        let (mut request, context) = if refinement {
            let (request, context) = f
                .repository
                .prepare_refinement_request(
                    &f.corpus,
                    DiscoveryRefinementRequest {
                        continue_evaluation: false,
                        request_id: Uuid::new_v4(),
                        base_proposal_id: parent.id,
                        base_revision: parent_revision.clone(),
                        reviewed_media_ids: None,
                        scope: DiscoveryRefinementScope::Remaining,
                        steering: DiscoverySteering {
                            target: DiscoveryRefinementTarget::Results,
                            instruction: "classic sci-fi from before CGI"
                                .into(),
                        },
                        keep_media_ids: Vec::new(),
                        exclude_media_ids: Vec::new(),
                    },
                )
                .await
                .unwrap();
            (request, Some(context))
        } else {
            let mut request = f.request.clone();
            request.request_id = Uuid::new_v4();
            request.prompt = "classic sci-fi from before CGI".into();
            (request, None)
        };
        let observed: DiscoveryQueryPlan = serde_json::from_str(include_str!(
            "fixtures/super-empty-semantic-plan.json"
        ))
        .unwrap();
        assert!(observed.semantic_criteria.is_empty());
        assert!(observed.assumptions.is_empty());
        let typed_error =
            ferrex_core::application::discovery_constraints::validate_plan(
                observed, &request,
            )
            .unwrap_err();
        assert!(
            typed_error
                .to_string()
                .contains("omitted semantic criteria")
        );
        assert!(request.filters.min_year.is_none());
        assert!(request.filters.max_year.is_none());

        let provider = PipelineProvider::new(PipelineMode::EmptySemantics);
        let runtime = pipeline_manager(&pool, provider.clone());
        // Classification is enabled: zero downstream dispatches must result
        // from rejection of the incomplete plan, not a disabled stage.
        request.pipeline.classifier_enabled = true;
        let prepared = runtime
            .prepare_discovery_with_refinement(
                f.corpus.clone(),
                request,
                f.repository.clone(),
                f.access.clone(),
                None,
                false,
                context,
            )
            .await
            .unwrap();
        let proposal_id = prepared.proposal_id;
        let error = runtime.execute_discovery(prepared).await.unwrap_err();
        let rejections =
            provider.planning_schema_rejections.lock().unwrap().clone();
        assert_eq!(rejections.len(), 3);
        assert!(
            rejections
                .iter()
                .all(|rejection| rejection == &rejections[0])
        );
        // The precise local semantic validation above and three identical
        // schema rejections remain diagnostic evidence. Local draft repairs
        // expose a safe Planning/PlanSchema code and counters, without a raw
        // provider/schema error or a fabricated output-recovery attempt.
        let ferrex_core::error::MediaError::DiscoveryFailed(failure) = &error
        else {
            panic!("Expected typed planner output failure: {error}");
        };
        assert_eq!(failure.kind, DiscoveryFailureKind::ProviderOutput);
        assert_eq!(failure.stage, DiscoveryFailureStage::Planning);
        assert!(failure.retryable);
        assert_eq!(failure.reason, Some(DiscoveryFailureReason::PlanSchema));
        assert_eq!(failure.details.validation_repairs, Some(2));
        assert_eq!(failure.details.model_dispatches, Some(3));
        assert_eq!(
            failure.details.attempts, None,
            "No output-limit recovery was dispatched"
        );
        assert_eq!(
            failure.to_string(),
            DiscoveryFailure::new(
                DiscoveryFailureKind::ProviderOutput,
                DiscoveryFailureStage::Planning,
                true,
                failure.details.clone()
            )
            .with_reason(DiscoveryFailureReason::PlanSchema)
            .to_string()
        );
        assert_eq!(provider.chats.load(Ordering::Relaxed), 3);
        assert_eq!(provider.classifications.load(Ordering::Relaxed), 0);
        assert_eq!(provider.researches.load(Ordering::Relaxed), 0);
        assert_eq!(provider.selection_turns.load(Ordering::Relaxed), 0);
        let failed = f.repository.read(&f.corpus, proposal_id).await.unwrap();
        assert!(matches!(failed.status, ProposalStatus::Failed));
        assert!(failed.proposal.is_none());
        assert_eq!(failed.failure.as_ref(), Some(failure));
        assert_eq!(failed.error.as_deref(), Some(failure.to_string().as_str()));
        assert_ne!(failed.error.as_deref(), Some(rejections[0].as_str()));
        let evaluations: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM semantic_discovery_evaluations WHERE proposal_id=$1",
        )
        .bind(proposal_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(evaluations, 0);
        assert!(
            f.repository
                .evaluated_window(
                    proposal_id,
                    0,
                    1,
                    DiscoveryConsideredSort::Title,
                )
                .await
                .unwrap()
                .is_empty()
        );
        let unchanged = f
            .repository
            .operation_for_proposal(&f.corpus, parent.id)
            .await
            .unwrap();
        assert_eq!(
            unchanged.proposal_revision.as_deref(),
            Some(parent_revision.as_str())
        );
        assert_eq!(
            serde_json::to_value(unchanged.record.proposal.unwrap()).unwrap(),
            serde_json::to_value(&parent).unwrap()
        );
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn stored_300_considered_candidates_allow_exact_35_member_atomic_save_and_readback(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 300).await;
    configure_pipeline(&mut f, 8, false);
    let provider = PipelineProvider::new(PipelineMode::PageAfter256);
    let runtime = pipeline_manager(&pool, provider.clone());
    let proposal = run_pipeline(&f, &runtime, f.request.clone()).await;
    assert_eq!(proposal.evaluation.as_ref().unwrap().evaluated_count, 300);
    assert_eq!(proposal.coverage.candidate_works, 300);
    // Unknown support never fills the requested quota. The current selector
    // advances through complete packed seeds until it has inspected the corpus.
    assert_eq!(proposal.evaluation.as_ref().unwrap().inspected_count, 300);
    assert!(proposal.choices.is_empty());
    assert!(proposal.candidates.is_empty());
    let inputs = provider.selection_inputs.lock().unwrap();
    let mut seeds: Vec<Vec<MediaID>> = Vec::new();
    let mut seed_ids = std::collections::HashSet::new();
    let mut page_calls = std::collections::BTreeMap::new();
    for input in inputs.iter() {
        let packet: Value = serde_json::from_str(
            input.messages[1]["content"].as_str().unwrap(),
        )
        .unwrap();
        assert_eq!(packet["target_count_this_round"], 8);
        assert_eq!(packet["already_selected_media_ids"], json!([]));
        let ids: Vec<MediaID> = packet["initial_candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|candidate| {
                serde_json::from_value(
                    candidate["evidence"]["media_id"].clone(),
                )
                .unwrap()
            })
            .collect();
        assert!(!ids.is_empty());
        if seeds.last() != Some(&ids) {
            assert!(ids.iter().all(|id| seed_ids.insert(*id)));
            seeds.push(ids);
        } else {
            assert_eq!(
                seeds.len(),
                1,
                "Only the first seed has the three scripted tool turns"
            );
        }
        for message in &input.messages {
            for call in message["tool_calls"].as_array().into_iter().flatten() {
                assert_eq!(call["function"]["name"], "candidate_page");
                let args: Value = serde_json::from_str(
                    call["function"]["arguments"].as_str().unwrap(),
                )
                .unwrap();
                assert_eq!(args, json!({"offset":256,"limit":32}));
                page_calls
                    .insert(call["id"].as_str().unwrap().to_owned(), args);
            }
        }
    }
    assert_eq!(
        page_calls.keys().cloned().collect::<Vec<_>>(),
        vec!["later-page-0", "later-page-1", "later-page-2"]
    );
    assert_eq!(inputs.len(), seeds.len() + 3);
    assert_eq!(
        provider.selection_turns.load(Ordering::Relaxed),
        inputs.len()
    );
    assert_eq!(provider.chats.load(Ordering::Relaxed), inputs.len() + 1);
    assert_eq!(provider.classifications.load(Ordering::Relaxed), 0);
    assert_eq!(provider.researches.load(Ordering::Relaxed), 0);
    drop(inputs);
    let expected: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM movie_references WHERE library_id=$1",
    )
    .bind(f.request.library_ids[0].0)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        seed_ids,
        expected
            .into_iter()
            .map(|id| MediaID::Movie(MovieID(id)))
            .collect::<std::collections::HashSet<_>>()
    );
    let baseline_calls = provider.calls();
    let mut cursor = None;
    let mut all = Vec::new();
    loop {
        let page = f
            .repository
            .considered_page(
                &f.corpus,
                proposal.id,
                DiscoveryConsideredPageRequest {
                    cursor,
                    page_size: 48,
                    sort: DiscoveryConsideredSort::Relevance,
                },
            )
            .await
            .unwrap();
        all.extend(page.items);
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(all.len(), 300);
    assert_eq!(
        all.iter()
            .map(|c| c.media_id)
            .collect::<std::collections::HashSet<_>>()
            .len(),
        300
    );
    assert_eq!(provider.calls(), baseline_calls);
    assert!(all.iter().all(|c| !c.classified && c.uncertain));
    assert!(
        all.iter().any(|c| c.inspected && c.rank > 256),
        "The final model inspected a later stored page without promoting unknown criterion support"
    );
    let reviewed: Vec<_> =
        all.iter().rev().take(35).map(|c| c.media_id).collect();
    let operation = f
        .repository
        .operation_for_proposal(&f.corpus, proposal.id)
        .await
        .unwrap();
    let request = CreateLiveCollectionFromProposalRequest {
        request_id: Uuid::new_v4(),
        authority: operation.authority,
        proposal_id: proposal.id,
        proposal_revision: operation.proposal_revision.unwrap(),
        evidence_revision: Some(
            proposal.evaluation.as_ref().unwrap().revision.clone(),
        ),
        reviewed_media_ids: reviewed.clone(),
        rule: operation.rule,
        title: "Exact 35 reviewed candidates".into(),
        refresh_interval_minutes: 60,
        automatic: false,
        pinned_media_ids: Vec::new(),
        excluded_media_ids: Vec::new(),
    };
    let repo = LiveCollectionRepository::new(pool.clone());
    let receipt = repo
        .create_from_proposal(&f.corpus, request.clone())
        .await
        .unwrap();
    assert_eq!(receipt.members, reviewed);
    assert_eq!(
        repo.state(f.owner, receipt.collection_id)
            .await
            .unwrap()
            .members,
        reviewed
    );
    assert!(
        repo.create_from_proposal(&f.corpus, request.clone())
            .await
            .unwrap()
            .replayed
    );
    assert_eq!(
        repo.read_creation(&f.corpus, request.request_id)
            .await
            .unwrap()
            .members,
        reviewed
    );
    assert_eq!(provider.calls(), baseline_calls);
    let hydrated = f
        .repository
        .considered_identities(&f.corpus, proposal.id, &reviewed)
        .await
        .unwrap();
    assert_eq!(
        hydrated
            .items
            .iter()
            .map(|c| c.media_id)
            .collect::<Vec<_>>(),
        reviewed
    );
    let refinement = DiscoveryRefinementRequest {
        continue_evaluation: false,
        request_id: Uuid::new_v4(),
        base_proposal_id: proposal.id,
        base_revision: request.proposal_revision.clone(),
        reviewed_media_ids: Some(reviewed.clone()),
        scope: DiscoveryRefinementScope::Remaining,
        steering: DiscoverySteering {
            target: DiscoveryRefinementTarget::Results,
            instruction: "Preserve the practical-effects choices I reviewed"
                .into(),
        },
        keep_media_ids: reviewed.clone(),
        exclude_media_ids: Vec::new(),
    };
    let (effective, context) = f
        .repository
        .prepare_refinement_request(&f.corpus, refinement)
        .await
        .unwrap();
    assert_eq!(effective.target_count, 35);
    assert_eq!(effective.pinned_media_ids, reviewed);
    let prepared = runtime
        .prepare_discovery_with_refinement(
            f.corpus.clone(),
            effective,
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
            Some(context),
        )
        .await
        .unwrap();
    let refined = runtime.execute_discovery(prepared).await.unwrap();
    assert_eq!(
        refined
            .choices
            .iter()
            .map(|c| c.media_id)
            .collect::<Vec<_>>(),
        reviewed
    );
    assert!(
        receipt.pinned.is_empty(),
        "Refine Keeps and manual additions are not collection Pins"
    );
    let mut stale = request.clone();
    stale.request_id = Uuid::new_v4();
    stale.evidence_revision = Some("stale".into());
    assert!(repo.create_from_proposal(&f.corpus, stale).await.is_err());
    let mut reordered = request.clone();
    reordered.reviewed_media_ids.reverse();
    assert!(
        repo.create_from_proposal(&f.corpus, reordered)
            .await
            .is_err()
    );
    let mut candidate = f
        .repository
        .evaluated_for_ids(proposal.id, &reviewed[..1])
        .await
        .unwrap()
        .remove(0);
    candidate.inspected = true;
    assert!(
        f.repository
            .store_evaluated(proposal.id, &candidate)
            .await
            .is_err()
    );
    sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1").bind(f.owner).execute(&pool).await.unwrap();
    assert!(
        f.repository
            .considered_page(
                &f.corpus,
                proposal.id,
                DiscoveryConsideredPageRequest {
                    cursor: Some(format!(
                        "{}.relevance.300",
                        proposal.evaluation.as_ref().unwrap().revision
                    )),
                    ..Default::default()
                }
            )
            .await
            .is_err()
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn explicit_80s_discover_and_refine_exclude_1991_2011_remakes_and_preserve_accumulated_decisions(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 8).await;
    configure_pipeline(&mut f, 8, true);
    let library = f.request.library_ids[0].0;
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM movie_references WHERE library_id=$1 ORDER BY id",
    )
    .bind(library)
    .fetch_all(&pool)
    .await
    .unwrap();
    let films = [
        ("The Terminator", 1984),
        ("Terminator 2", 1991),
        ("The Thing", 1982),
        ("The Thing", 2011),
        ("Captain America: The First Avenger", 2011),
        ("Alien", 1979),
        ("Dune", 1984),
        ("Frankenstein", 1931),
    ];
    for (id, (title, year)) in ids.iter().zip(films) {
        sqlx::query("UPDATE movie_metadata SET title=$2,release_date=make_date($3,1,1),overview='Practical creature effects and model photography' WHERE movie_id=$1").bind(id).bind(title).bind(year).execute(&pool).await.unwrap();
        sqlx::query("UPDATE movie_references SET title=$2 WHERE id=$1")
            .bind(id)
            .bind(title)
            .execute(&pool)
            .await
            .unwrap();
        // Relational fallback values are observed, not complete metadata.
        // This scenario requires known date/genre exclusions and exact Save
        // revalidation, so seed the same server-owned typed snapshot for both.
        let fetched_at = chrono::Utc::now().timestamp();
        let tmdb_id: i64 = sqlx::query_scalar(
            "SELECT tmdb_id FROM movie_references WHERE id=$1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let snapshot: ferrex_model::details::EnhancedMovieDetails = serde_json::from_value(json!({
            "id":tmdb_id,
            "title":title,
            "release_date":format!("{year}-01-01"),
            "overview":"Practical creature effects and model photography",
            "genres":[{"id":878,"name":"Science Fiction"}],
            "images":ferrex_model::image::MediaImages::default(),
            "cast":[],
            "crew":[],
            "external_ids":ferrex_model::details::ExternalIds::default(),
            "metadata_coverage":[
                {"field":"title","scope":"movie","fetched_at":fetched_at},
                {"field":"release_date","scope":"movie","fetched_at":fetched_at},
                {"field":"overview","scope":"movie","fetched_at":fetched_at},
                {"field":"genres","scope":"movie","fetched_at":fetched_at}
            ]
        })).unwrap();
        assert_eq!(snapshot.id, u64::try_from(tmdb_id).unwrap());
        sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) SELECT 'movie',id,tmdb_id,$2,now() FROM movie_references WHERE id=$1")
            .bind(id).bind(serde_json::to_value(snapshot).unwrap()).execute(&pool).await.unwrap();
    }
    sqlx::query("UPDATE movie_genres SET genre_id=878,name='Science Fiction' WHERE library_id=$1").bind(library).execute(&pool).await.unwrap();
    f.corpus = f.access.resolve_corpus(f.owner).await.unwrap();
    let provider = PipelineProvider::new(PipelineMode::Normal);
    let runtime = pipeline_manager(&pool, provider.clone());
    let generic = run_pipeline(&f, &runtime, f.request.clone()).await;
    let input = provider.planning_inputs.lock().unwrap()[0].clone();
    assert_eq!(input["immutable_explicit_filters"]["genres_all"], json!([]));
    assert!(input["immutable_explicit_filters"]["min_year"].is_null());
    assert!(input["immutable_explicit_filters"]["max_year"].is_null());
    assert_eq!(generic.coverage.eligible_works, 8);

    f.request.request_id = Uuid::new_v4();
    f.request.prompt = "classic sci-fi from before CGI".into();
    let classic = run_pipeline(&f, &runtime, f.request.clone()).await;
    let input = provider
        .planning_inputs
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    let explicit: HardFilters =
        serde_json::from_value(input["immutable_explicit_filters"].clone())
            .unwrap();
    assert!(explicit.genres_all.is_empty());
    assert!(explicit.min_year.is_none() && explicit.max_year.is_none());
    assert!(
        input["code_recognized_clauses"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(classic.query_plan.as_ref().unwrap().version, 3);
    assert_eq!(
        classic
            .query_plan
            .as_ref()
            .unwrap()
            .logic
            .as_ref()
            .unwrap()
            .deterministic_filters
            .len(),
        1
    );
    assert_eq!(classic.coverage.eligible_works, 5);
    assert!(
        classic.choices.iter().all(|c| c
            .facts
            .iter()
            .any(|fact| fact.starts_with("Release year:")))
    );
    let term = MediaID::Movie(MovieID(ids[0]));
    let dune = MediaID::Movie(MovieID(ids[6]));
    let op = f
        .repository
        .operation_for_proposal(&f.corpus, classic.id)
        .await
        .unwrap();
    let conflicting = DiscoveryRefinementRequest {
        continue_evaluation: false,
        request_id: Uuid::new_v4(),
        base_proposal_id: classic.id,
        base_revision: op.proposal_revision.clone().unwrap(),
        reviewed_media_ids: None,
        scope: DiscoveryRefinementScope::Remaining,
        steering: DiscoverySteering {
            target: DiscoveryRefinementTarget::Results,
            instruction: "Specifically ’80s science fiction".into(),
        },
        keep_media_ids: vec![MediaID::Movie(MovieID(ids[1]))],
        exclude_media_ids: Vec::new(),
    };
    let (conflicting_request, conflicting_context) = f
        .repository
        .prepare_refinement_request(&f.corpus, conflicting)
        .await
        .unwrap();
    let conflicting_run = runtime
        .prepare_discovery_with_refinement(
            f.corpus.clone(),
            conflicting_request,
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
            Some(conflicting_context),
        )
        .await
        .unwrap();
    assert!(
        matches!(
            runtime.execute_discovery(conflicting_run).await,
            Err(ferrex_core::error::MediaError::Conflict(_))
        ),
        "The previewed 1980s branch must reject a retained 1991 Keep"
    );
    let refinement = DiscoveryRefinementRequest {
        continue_evaluation: false,
        request_id: Uuid::new_v4(),
        base_proposal_id: classic.id,
        base_revision: op.proposal_revision.unwrap(),
        reviewed_media_ids: None,
        scope: DiscoveryRefinementScope::Remaining,
        steering: DiscoverySteering {
            target: DiscoveryRefinementTarget::Results,
            instruction: "Specifically classic ’80s sci-fi from before CGI"
                .into(),
        },
        keep_media_ids: vec![term],
        exclude_media_ids: vec![dune],
    };
    let (effective, context) = f
        .repository
        .prepare_refinement_request(&f.corpus, refinement)
        .await
        .unwrap();
    let prepared = runtime
        .prepare_discovery_with_refinement(
            f.corpus.clone(),
            effective,
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
            Some(context),
        )
        .await
        .unwrap();
    let refined = runtime.execute_discovery(prepared).await.unwrap();
    let input = provider
        .planning_inputs
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    let explicit: HardFilters =
        serde_json::from_value(input["immutable_explicit_filters"].clone())
            .unwrap();
    assert!(explicit.min_year.is_none());
    assert!(explicit.max_year.is_none());
    assert!(explicit.exclude_media_ids.contains(&dune));
    assert_eq!(refined.eligibility.as_ref().unwrap().filters.min_year, None);
    assert_eq!(refined.eligibility.as_ref().unwrap().filters.max_year, None);
    assert!(refined.choices.iter().any(|c| c.media_id == term));
    assert_eq!(
        refined
            .choices
            .iter()
            .map(|c| c.media_id)
            .collect::<std::collections::HashSet<_>>(),
        [term, MediaID::Movie(MovieID(ids[2]))]
            .into_iter()
            .collect::<std::collections::HashSet<_>>()
    );
    let op = f
        .repository
        .operation_for_proposal(&f.corpus, refined.id)
        .await
        .unwrap();
    let next = DiscoveryRefinementRequest {
        continue_evaluation: false,
        request_id: Uuid::new_v4(),
        base_proposal_id: refined.id,
        base_revision: op.proposal_revision.unwrap(),
        reviewed_media_ids: None,
        scope: DiscoveryRefinementScope::Remaining,
        steering: DiscoverySteering {
            target: DiscoveryRefinementTarget::Results,
            instruction: "More action, without CGI-heavy films".into(),
        },
        keep_media_ids: Vec::new(),
        exclude_media_ids: Vec::new(),
    };
    let (effective, _) = f
        .repository
        .prepare_refinement_request(&f.corpus, next)
        .await
        .unwrap();
    assert!(effective.filters.min_year.is_none());
    assert!(effective.filters.max_year.is_none());
    assert!(effective.filters.exclude_media_ids.contains(&dune));
    let mut direct = f.request.clone();
    direct.request_id = Uuid::new_v4();
    direct.prompt = "classic ’80s sci-fi from before CGI, not horror".into();
    let direct = run_pipeline(&f, &runtime, direct).await;
    assert_eq!(direct.coverage.eligible_works, 3);
    assert!(
        direct.candidates.iter().all(|e| e
            .metadata
            .year
            .is_some_and(|y| (1980..=1989).contains(&y)))
    );
    let input = provider
        .planning_inputs
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    let explicit: HardFilters =
        serde_json::from_value(input["immutable_explicit_filters"].clone())
            .unwrap();
    assert!(explicit.min_year.is_none());
    assert!(explicit.max_year.is_none());

    // Contradictory typed controls, rather than a guessed prose intersection,
    // reject before reservation or any provider dispatch.
    let before_conflict = provider.calls();
    let mut conflicting = f.request.clone();
    conflicting.request_id = Uuid::new_v4();
    conflicting.filters.min_year = Some(1990);
    conflicting.filters.max_year = Some(1989);
    assert!(
        runtime
            .prepare_discovery(
                f.corpus.clone(),
                conflicting,
                f.repository.clone(),
                f.access.clone(),
                None,
                false
            )
            .await
            .is_err()
    );
    assert_eq!(provider.calls(), before_conflict);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn independent_missing_evidence_remains_uncertain_and_uncalibrated_without_false_exclusion(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 32).await;
    configure_pipeline(&mut f, 30, true);
    let provider = PipelineProvider::new(PipelineMode::MissingEvidence);
    let runtime = pipeline_manager(&pool, provider.clone());
    let p = run_pipeline(&f, &runtime, f.request.clone()).await;
    assert_eq!(p.evaluation.as_ref().unwrap().evaluated_count, 32);
    assert_eq!(p.evaluation.as_ref().unwrap().classified_count, 32);
    assert!(
        p.choices.is_empty(),
        "Unknown criterion support cannot satisfy a primary-pick quota"
    );
    assert!(provider.peak.load(Ordering::Relaxed) <= 4);
    assert!(provider.researches.load(Ordering::Relaxed) <= 64);
    let records = f
        .repository
        .evaluated_window(p.id, 0, 96, DiscoveryConsideredSort::Relevance)
        .await
        .unwrap();
    assert!(records.iter().all(|r| {
        r.judgment.as_ref().is_some_and(|j| {
            !j.calibrated && j.evidence_hash == r.evidence_hash
        })
    }));
    assert!(records.iter().all(|r| r.uncertain));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn evidence_failures_preserve_partial_snapshot_without_primary_padding(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 20).await;
    configure_pipeline(&mut f, 12, true);
    for mode in [
        PipelineMode::BudgetStop,
        PipelineMode::UnavailableClassifier,
        PipelineMode::UnavailableResearch,
    ] {
        let provider = PipelineProvider::new(mode);
        let runtime = pipeline_manager(&pool, provider.clone());
        let mut request = f.request.clone();
        request.request_id = Uuid::new_v4();
        let p = run_pipeline(&f, &runtime, request).await;
        assert!(!p.evaluation.as_ref().unwrap().complete);
        assert!(p.evaluation.as_ref().unwrap().partial_reason.is_some());
        assert_eq!(p.evaluation.as_ref().unwrap().evaluated_count, 20);
        if mode == PipelineMode::BudgetStop {
            assert_eq!(provider.selection_turns.load(Ordering::Relaxed), 0);
            assert!(p.choices.is_empty());
        } else {
            assert!(
                p.choices.is_empty(),
                "Missing current evidence remains considered, with no primary padding"
            );
        }
        assert_eq!(
            f.repository
                .considered_page(&f.corpus, p.id, Default::default())
                .await
                .unwrap()
                .total,
            20
        );
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn cancelled_pipeline_and_stale_authority_do_not_publish_a_reviewable_proposal(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 4).await;
    configure_pipeline(&mut f, 3, false);
    let provider = PipelineProvider::new(PipelineMode::PendingPlan);
    let runtime = pipeline_manager(&pool, provider.clone());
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
    let run_id = prepared.run_id;
    let proposal_id = prepared.proposal_id;
    let task = tokio::spawn({
        let runtime = runtime.clone();
        async move { runtime.execute_discovery(prepared).await }
    });
    provider.dispatched.notified().await;
    runtime
        .cancel_run(
            run_id,
            Some(f.owner),
            IntelligenceRunCancelRequest::default(),
        )
        .await
        .unwrap();
    assert!(task.await.unwrap().is_err());
    let cancelled = f.repository.read(&f.corpus, proposal_id).await.unwrap();
    assert_eq!(cancelled.status, ProposalStatus::Cancelled);
    assert!(cancelled.proposal.is_none());
    assert_eq!(provider.chats.load(Ordering::Relaxed), 1);
    assert_eq!(provider.selection_turns.load(Ordering::Relaxed), 0);
    assert_eq!(provider.classifications.load(Ordering::Relaxed), 0);
    assert_eq!(provider.researches.load(Ordering::Relaxed), 0);
    let provider = PipelineProvider::new(PipelineMode::Normal);
    *provider.revoke_after_selection.lock().unwrap() =
        Some((pool.clone(), f.owner));
    let runtime = pipeline_manager(&pool, provider.clone());
    let mut request = f.request.clone();
    request.request_id = Uuid::new_v4();
    let prepared = runtime
        .prepare_discovery(
            f.corpus.clone(),
            request,
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap();
    let proposal_id = prepared.proposal_id;
    let error = runtime.execute_discovery(prepared).await.unwrap_err();
    assert!(matches!(
        &error,
        ferrex_core::error::MediaError::Conflict(_)
    ));
    assert_eq!(provider.selection_turns.load(Ordering::Relaxed), 1);
    let before_read = provider.calls();
    assert_safe_interrupted_partial(
        &f,
        proposal_id,
        4,
        DiscoveryFailureKind::AccessChanged,
    )
    .await;
    assert_fresh_authority_rejects(&f, proposal_id).await;
    assert_eq!(provider.calls(), before_read);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn exact_identity_mismatch_is_not_replaced_with_a_familiar_movie(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 6).await;
    configure_pipeline(&mut f, 4, false);
    let provider = PipelineProvider::new(PipelineMode::WrongIdentity);
    let runtime = pipeline_manager(&pool, provider.clone());
    let p = run_pipeline(&f, &runtime, f.request.clone()).await;
    assert!(p.choices.is_empty());
    assert!(!p.evaluation.as_ref().unwrap().complete);
    assert_eq!(p.evaluation.as_ref().unwrap().evaluated_count, 6);
    assert_eq!(provider.selection_turns.load(Ordering::Relaxed), 2);
    assert!(
        p.evaluation
            .as_ref()
            .unwrap()
            .partial_reason
            .as_deref()
            .unwrap()
            .contains("identity mismatches (year)")
    );
    let reports = final_validation_reports(&runtime, &p, f.owner).await;
    assert_eq!(reports.len(), 2);
    assert!(
        reports
            .iter()
            .all(|report| report["identity_field_counts"]["year"] == 1)
    );
    assert!(
        reports
            .iter()
            .all(|report| report["missing_keep_count"] == 0)
    );
}

async fn final_validation_reports(
    runtime: &IntelligenceRunManager,
    proposal: &DiscoveryProposal,
    owner: Uuid,
) -> Vec<Value> {
    runtime.run_events(ferrex_core::api::types::intelligence::IntelligenceRunEventsRequest {
        run_id:proposal.run_id,after_sequence:None,limit:100,
    },Some(owner)).await.unwrap().events.into_iter().filter_map(|event|event.payload.get("validation").cloned()).collect()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn final_selection_fix_repairs_once_on_the_same_packet_and_preserves_catalog_rationale(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 6).await;
    configure_pipeline(&mut f, 4, true);
    compact_fixture_evidence(&pool, &mut f).await;
    for mode in [
        PipelineMode::WrongIdentityThenCorrect,
        PipelineMode::DuplicateThenCorrect,
        PipelineMode::UnknownReferenceThenCorrect,
        PipelineMode::InvalidJsonThenCorrect,
        PipelineMode::TaggedJsonThenCorrect,
        PipelineMode::TaggedSchemaThenCorrect,
    ] {
        let provider = PipelineProvider::new(mode);
        let runtime = pipeline_manager(&pool, provider.clone());
        let mut request = f.request.clone();
        request.request_id = Uuid::new_v4();
        request.pipeline.classifier_enabled = true;
        let proposal = run_pipeline(&f, &runtime, request).await;
        assert_eq!(proposal.choices.len(), 4, "{mode:?}");
        assert!(proposal.evaluation.as_ref().unwrap().complete, "{mode:?}");
        assert_eq!(
            provider.selection_turns.load(Ordering::Relaxed),
            2,
            "{mode:?}"
        );
        let inputs = provider.selection_inputs.lock().unwrap();
        assert_eq!(inputs.len(), 2);
        assert_eq!(
            inputs[1].messages[..inputs[0].messages.len()],
            inputs[0].messages
        );
        assert_eq!(inputs[1].messages.len(), inputs[0].messages.len() + 1);
        assert!(inputs[1].tools.is_empty());
        assert_eq!(inputs[0].profile, inputs[1].profile);
        assert_eq!(inputs[0].response_schema, inputs[1].response_schema);
        drop(inputs);
        let reports =
            final_validation_reports(&runtime, &proposal, f.owner).await;
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[1]["rejected_count"], 0);
        assert_eq!(reports[1]["accepted_count"], 4);
        match mode {
            PipelineMode::WrongIdentityThenCorrect => {
                assert_eq!(reports[0]["identity_field_counts"]["year"], 1)
            }
            PipelineMode::DuplicateThenCorrect => assert_eq!(
                reports[0]["rejection_counts"]["duplicate_reference"],
                1
            ),
            PipelineMode::UnknownReferenceThenCorrect => assert_eq!(
                reports[0]["rejection_counts"]["unknown_reference"],
                1
            ),
            PipelineMode::TaggedSchemaThenCorrect => {
                assert_eq!(reports[0]["category"], "schema_violation")
            }
            _ => assert_eq!(reports[0]["category"], "invalid_json"),
        }
        assert!(
            reports
                .iter()
                .all(|report| report.get("rejections").is_none())
        );
        for choice in &proposal.choices {
            assert!(choice.interpretation.contains("Catalog evidence used."));
            assert!(choice.interpretation.contains("Release year: 2024"));
            assert!(choice.interpretation.contains("Catalog genres: Drama"));
            assert!(
                choice.interpretation.starts_with("Catalog evidence used.")
            );
            assert!(choice.selection_rationale.is_some());
            assert!(
                !reports[0].to_string().contains(&choice.title),
                "Audit counts must not retain model/catalog text"
            );
        }
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn final_selection_fix_never_waives_filters_or_reselects_a_retained_keep(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 8).await;
    let excluded = f.request.filters.exclude_media_ids[0];
    configure_pipeline(&mut f, 4, true);
    compact_fixture_evidence(&pool, &mut f).await;
    // With equal supported probabilities and lexical scores, the repository
    // orders these Movie rows by UUID. Put the Keep after the first full seed.
    let kept: Uuid = sqlx::query_scalar("SELECT id FROM movie_references WHERE library_id=$1 AND id<>$2 ORDER BY id DESC LIMIT 1")
        .bind(f.request.library_ids[0].0).bind(excluded.as_uuid()).fetch_one(&pool).await.unwrap();
    let kept = MediaID::Movie(MovieID(kept));
    f.request.pinned_media_ids = vec![kept];
    f.request.filters = HardFilters {
        media_kinds: vec![ferrex_core::api::types::lab::MediaKind::Movie],
        min_year: Some(2024),
        max_year: Some(2024),
        genres_all: vec!["Drama".into()],
        exclude_media_ids: vec![excluded],
        ..Default::default()
    };
    let mut eligible_filters = f.request.filters.clone();
    eligible_filters.available_only = true;
    for mode in [
        PipelineMode::WrongIdentityThenCorrect,
        PipelineMode::RepeatRetainedKeep,
    ] {
        let provider = PipelineProvider::new(mode);
        let runtime = pipeline_manager(&pool, provider.clone());
        let mut request = f.request.clone();
        request.request_id = Uuid::new_v4();
        let proposal = run_pipeline(&f, &runtime, request).await;
        assert_eq!(
            proposal
                .choices
                .iter()
                .filter(|choice| choice.media_id == kept)
                .count(),
            1
        );
        assert!(
            !proposal
                .choices
                .iter()
                .any(|choice| choice.media_id == excluded)
        );
        assert_eq!(
            serde_json::to_value(
                &proposal.query_plan.as_ref().unwrap().hard_filters
            )
            .unwrap(),
            serde_json::to_value(&eligible_filters).unwrap()
        );
        assert_eq!(provider.selection_turns.load(Ordering::Relaxed), 2);
        let rows = f
            .repository
            .evaluated_window(
                proposal.id,
                0,
                8,
                DiscoveryConsideredSort::Relevance,
            )
            .await
            .unwrap();
        let packet_id = |candidate: &Value| {
            rows.iter()
                .find(|row| {
                    candidate["evidence"]["reference"] == row.evidence.reference
                })
                .unwrap()
                .evidence
                .metadata
                .media_id
        };
        let inputs = provider.selection_inputs.lock().unwrap();
        let packet: Value = serde_json::from_str(
            inputs[0].messages[1]["content"].as_str().unwrap(),
        )
        .unwrap();
        let initial = packet["initial_candidates"].as_array().unwrap();
        assert!(
            initial.len() >= 3,
            "compact seed exposes the eligible corpus without byte-driven dropping"
        );
        assert!(initial.iter().all(|candidate| packet_id(candidate) != kept
            && packet_id(candidate) != excluded));
        assert_eq!(packet["already_selected_media_ids"], json!([kept]));
        let mut corrected_members = vec![kept];
        corrected_members.extend(
            initial.iter().take(3).map(|candidate| packet_id(candidate)),
        );
        assert!(inputs[1].tools.is_empty());
        assert_eq!(
            &inputs[1].messages[..inputs[0].messages.len()],
            &inputs[0].messages
        );
        drop(inputs);
        assert!(rows.iter().all(|row| row.evidence.metadata.media_id == kept
            || (row.judgment.as_ref().is_some_and(|judgment| {
                judgment.match_probability == Some(0.7)
            }) && row.lexical_rank == rows[0].lexical_rank)));
        assert_eq!(rows.last().unwrap().evidence.metadata.media_id, kept);
        if mode == PipelineMode::RepeatRetainedKeep {
            assert_eq!(
                proposal.choices.len(),
                1,
                "Reject the entire invalid batch and preserve only the server-retained Keep"
            );
            assert!(
                proposal
                    .evaluation
                    .as_ref()
                    .unwrap()
                    .partial_reason
                    .as_deref()
                    .unwrap()
                    .contains("unknown candidate references")
            );
        } else {
            assert_eq!(proposal.choices.len(), 4);
            assert_eq!(
                proposal
                    .choices
                    .iter()
                    .map(|choice| choice.media_id)
                    .collect::<Vec<_>>(),
                corrected_members
            );
        }
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn final_selection_fix_rechecks_changed_evidence_before_a_correction(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 6).await;
    let changed = f.request.reference_media_ids[0];
    for reference_context in [true, false] {
        configure_pipeline(&mut f, 4, false);
        f.request.request_id = Uuid::new_v4();
        compact_fixture_evidence(&pool, &mut f).await;
        if reference_context {
            f.request.reference_media_ids = vec![changed];
            // This mutation must be caught by the reference fence, even when
            // the reference is excluded from every selectable packet.
            f.request.filters.exclude_media_ids = vec![changed];
        }
        let provider =
            PipelineProvider::new(PipelineMode::WrongIdentityThenCorrect);
        *provider.mutate_before_correction.lock().unwrap() =
            Some((pool.clone(), reference_context.then_some(changed)));
        let runtime = pipeline_manager(&pool, provider.clone());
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
        let proposal_id = prepared.proposal_id;
        let error = runtime.execute_discovery(prepared).await.unwrap_err();
        assert!(matches!(
            &error,
            ferrex_core::error::MediaError::Conflict(_)
        ));
        assert_eq!(provider.selection_turns.load(Ordering::Relaxed), 1);
        let before_read = provider.calls();
        assert_safe_interrupted_partial(
            &f,
            proposal_id,
            if reference_context { 5 } else { 6 },
            DiscoveryFailureKind::AccessChanged,
        )
        .await;
        assert_eq!(provider.calls(), before_read);
        let inputs = provider.selection_inputs.lock().unwrap();
        let packet: Value = serde_json::from_str(
            inputs[0].messages[1]["content"].as_str().unwrap(),
        )
        .unwrap();
        if reference_context {
            assert_eq!(
                packet["reference_context"].as_array().unwrap().len(),
                1
            );
            assert_eq!(
                packet["reference_context"][0]["title"],
                "Known Reference"
            );
            assert!(
                packet["initial_candidates"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|candidate| candidate["evidence"]["identity"]
                        != packet["reference_context"][0]["identity"])
            );
        } else {
            assert!(packet["reference_context"].as_array().unwrap().is_empty());
            assert!(
                !packet["initial_candidates"].as_array().unwrap().is_empty()
            );
        }
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn final_selection_fix_does_not_retry_timeouts_paid_stop_or_tool_schema_errors(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 6).await;
    configure_pipeline(&mut f, 4, false);
    for mode in [
        PipelineMode::PendingFinal,
        PipelineMode::WrongIdentityPaidStop,
        PipelineMode::UntaggedToolSchema,
    ] {
        let provider = PipelineProvider::new(mode);
        let runtime = pipeline_manager_with_timeout(
            &pool,
            provider.clone(),
            if mode == PipelineMode::PendingFinal {
                Duration::from_millis(50)
            } else {
                Duration::from_secs(60)
            },
        );
        let mut request = f.request.clone();
        request.request_id = Uuid::new_v4();
        let proposal = run_pipeline(&f, &runtime, request).await;
        assert!(proposal.choices.is_empty(), "{mode:?}");
        assert!(!proposal.evaluation.as_ref().unwrap().complete);
        assert_eq!(
            provider.selection_turns.load(Ordering::Relaxed),
            1,
            "{mode:?}"
        );
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn malformed_advisory_citations_preserve_identity_valid_pipeline_selection(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 6).await;
    configure_pipeline(&mut f, 4, true);
    let runtime = pipeline_manager(
        &pool,
        PipelineProvider::new(PipelineMode::BadCitations),
    );
    let p = run_pipeline(&f, &runtime, f.request.clone()).await;
    assert_eq!(p.choices.len(), 4);
    assert!(p.choices.iter().all(|c| !c.facts.is_empty()));
    assert_eq!(p.evaluation.as_ref().unwrap().evaluated_count, 6);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn changed_reference_evidence_cannot_be_redisclosed_after_a_planning_tool_turn(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 6).await;
    let reference = f.request.reference_media_ids[0];
    configure_pipeline(&mut f, 4, false);
    f.request.reference_media_ids = vec![reference];
    let provider = PipelineProvider::new(PipelineMode::Normal);
    *provider.mutate_reference_after_planning.lock().unwrap() =
        Some((pool.clone(), reference));
    let runtime = pipeline_manager(&pool, provider.clone());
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
    let proposal_id = prepared.proposal_id;
    assert!(matches!(
        runtime.execute_discovery(prepared).await,
        Err(ferrex_core::error::MediaError::Conflict(_))
    ));
    assert_eq!(
        provider.chats.load(Ordering::Relaxed),
        1,
        "The second model turn must not receive changed reference evidence"
    );
    assert!(
        f.repository
            .read(&f.corpus, proposal_id)
            .await
            .unwrap()
            .proposal
            .is_none()
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn timed_out_classifier_preserves_considered_candidates_without_primary_padding(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 20).await;
    configure_pipeline(&mut f, 12, true);
    let provider = PipelineProvider::new(PipelineMode::PendingClassifier);
    let runtime = pipeline_manager_with_timeout(
        &pool,
        provider.clone(),
        Duration::from_millis(20),
    );
    let proposal = run_pipeline(&f, &runtime, f.request.clone()).await;
    assert!(
        proposal.choices.is_empty(),
        "A timed-out classifier leaves unknown support reviewable without promoting it"
    );
    assert!(!proposal.evaluation.as_ref().unwrap().complete);
    assert!(
        proposal
            .evaluation
            .as_ref()
            .unwrap()
            .partial_reason
            .as_ref()
            .unwrap()
            .contains("deadline")
    );
    let before_browse = provider.calls();
    let page = f
        .repository
        .considered_page(&f.corpus, proposal.id, Default::default())
        .await
        .unwrap();
    assert_eq!(page.total, 20);
    assert!(page.items.iter().all(|c| c.uncertain && !c.classified));
    assert_eq!(provider.calls(), before_browse);
}

#[test]
fn archived_wire_preserves_digest_and_rejects_missing_pipeline() {
    let wire: Value = serde_json::from_str(include_str!(
        "fixtures/legacy_v2_wire_contract.json"
    ))
    .unwrap();
    // Preserve the archived artifact's digest as raw history. It cannot be
    // decoded as a current request/rule and is never given default settings.
    assert_eq!(
        ferrex_core::application::lab_selection::canonical_hash(&wire).unwrap(),
        "v1:4df14e3c10500560df00f9a1fe92c682ff4d99d2055ebc4ddbbf5cc6c10b5821"
    );
    assert!(
        serde_json::from_value::<DiscoveryProposal>(wire[0].clone()).is_err()
    );
    assert!(serde_json::from_value::<DiscoveryRule>(wire[1].clone()).is_err());
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn frozen_candidate_flags_and_lookups_preserve_media_kind_when_uuids_collide(
    pool: PgPool,
) {
    use ferrex_core::{
        application::lab_selection::canonical_hash,
        database::repositories::semantic_discovery::EvaluatedCandidate,
    };
    let mut f = fixture(&pool, 2).await;
    configure_pipeline(&mut f, 1, false);
    let runtime =
        pipeline_manager(&pool, PipelineProvider::new(PipelineMode::Normal));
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
    let plan = DiscoveryQueryPlan {
        logic: None,
        version: 1,
        explicit_filters: Default::default(),
        hard_filters: Default::default(),
        semantic_criteria: vec![DiscoverySemanticCriterion {
            research_recipe: None,
            id: "fit".into(),
            question: "Does this exact work fit?".into(),
            ..Default::default()
        }],
        assumptions: Vec::new(),
        recognized_clauses: Vec::new(),
        conflicts: Vec::new(),
    };
    let plan_revision = f
        .repository
        .begin_evaluation(prepared.proposal_id, &plan)
        .await
        .unwrap();
    let evidence = f
        .repository
        .corpus_window(&f.corpus, &f.request.library_ids, None, false)
        .await
        .unwrap()
        .remove(0)
        .evidence;
    let movie_id = evidence.metadata.media_id;
    let mut movie = EvaluatedCandidate {
        evidence_hash: canonical_hash(&evidence).unwrap(),
        evidence,
        judgment: None,
        judgment_history: Vec::new(),
        lexical_rank: 0,
        inspected: false,
        selected: false,
        uncertain: true,
        rank: 0,
    };
    movie.evidence.reference =
        format!("E{}.movie.{}", prepared.run_id, movie_id.as_uuid());
    movie.evidence_hash = canonical_hash(&movie.evidence).unwrap();
    let mut series = movie.clone();
    series.evidence.metadata.media_id =
        MediaID::Series(ferrex_model::SeriesID(*movie_id.as_uuid()));
    series.evidence.reference =
        format!("E{}.series.{}", prepared.run_id, movie_id.as_uuid());
    series.evidence_hash = canonical_hash(&series.evidence).unwrap();
    f.repository
        .store_evaluated(prepared.proposal_id, &movie)
        .await
        .unwrap();
    f.repository
        .store_evaluated(prepared.proposal_id, &series)
        .await
        .unwrap();
    let lookup = f
        .repository
        .evaluated_for_ids(prepared.proposal_id, &[movie_id])
        .await
        .unwrap();
    assert_eq!(lookup.len(), 1);
    assert_eq!(lookup[0].evidence.metadata.media_id, movie_id);
    f.repository
        .mark_inspected(prepared.proposal_id, &[movie_id])
        .await
        .unwrap();
    let choice = DiscoveryChoice {
        selection_rationale: None,
        card: None,
        media_id: movie_id,
        title: movie.evidence.metadata.title.clone(),
        evidence_reference: movie.evidence.reference.clone(),
        facts: Vec::new(),
        interpretation: "Fixture identity".into(),
        uncertain: Some(true),
    };
    let snapshot = f
        .repository
        .finalize_evaluation(
            prepared.proposal_id,
            plan_revision,
            true,
            None,
            &[choice],
        )
        .await
        .unwrap();
    assert_eq!(snapshot.evaluated_count, 2);
    assert_eq!(snapshot.inspected_count, 1);
    let rows = f
        .repository
        .evaluated_window(
            prepared.proposal_id,
            0,
            2,
            DiscoveryConsideredSort::Relevance,
        )
        .await
        .unwrap();
    assert!(
        rows.iter()
            .find(|c| c.evidence.metadata.media_id == movie_id)
            .unwrap()
            .selected
    );
    assert!(
        !rows
            .iter()
            .find(|c| c.evidence.metadata.media_id
                == series.evidence.metadata.media_id)
            .unwrap()
            .selected
    );
    assert!(
        !rows
            .iter()
            .find(|c| c.evidence.metadata.media_id
                == series.evidence.metadata.media_id)
            .unwrap()
            .inspected
    );
    runtime.abandon_discovery(prepared).await.unwrap();
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn rationale_survives_chunked_selection_refine_readback_and_exact_save(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 40).await;
    configure_pipeline(&mut f, 30, true);
    compact_fixture_evidence(&pool, &mut f).await;
    f.request.prompt = "Reflective character-focused dramas with a practical-effects sensibility".into();
    f.request.filters.min_year = Some(2024);
    f.request.filters.max_year = Some(2024);
    f.request.filters.genres_all = vec!["Drama".into()];
    let provider = PipelineProvider::new(PipelineMode::Normal);
    let runtime = pipeline_manager(&pool, provider.clone());
    let parent = run_pipeline(&f, &runtime, f.request.clone()).await;
    assert_eq!(parent.choices.len(), 30);
    assert_eq!(provider.selection_turns.load(Ordering::Relaxed), 3);
    assert!(
        !parent.evaluation.as_ref().unwrap().complete,
        "eight untouched candidates remain pending after32 admissions"
    );
    assert_eq!(
        parent
            .choices
            .iter()
            .map(|c| c.media_id)
            .collect::<std::collections::HashSet<_>>()
            .len(),
        30
    );
    for choice in &parent.choices {
        let reason = choice.selection_rationale.as_ref().unwrap();
        assert_eq!(reason.version, DISCOVERY_SELECTION_RATIONALE_VERSION);
        assert_eq!(reason.text, fixture_rationale(&json!(choice.title)));
        assert!(choice.interpretation.starts_with("Catalog evidence used."));
        assert!(!choice.interpretation.contains("Uncertain match:"));
        assert!(choice.facts.iter().all(|fact| !fact.contains("I selected")));
    }
    for input in provider.selection_inputs.lock().unwrap().iter() {
        let packet: Value = serde_json::from_str(
            input.messages[1]["content"].as_str().unwrap(),
        )
        .unwrap();
        assert!(packet["target_count_this_round"].as_u64().unwrap() <= 12);
        assert!(packet["initial_candidates"].as_array().unwrap().len() <= 12);
        for candidate in packet["initial_candidates"].as_array().unwrap() {
            let annotations = &candidate["classifier"];
            assert_eq!(annotations["calibrated"], false);
            assert_eq!(annotations["criteria"][0]["criterion_id"], "practical");
            assert_eq!(annotations["criteria"][0]["match_probability"], 0.7);
            assert_eq!(
                annotations["criteria"][0]["evidence_sufficiency_probability"],
                0.9
            );
            assert!(annotations["criteria"][0].get("raw").is_none());
            assert!(annotations.get("raw").is_none());
        }
    }
    let parent_operation = f
        .repository
        .operation_for_proposal(&f.corpus, parent.id)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(
            parent_operation.record.proposal.as_ref().unwrap()
        )
        .unwrap(),
        serde_json::to_value(&parent).unwrap()
    );
    let kept = parent.choices[0].media_id;
    let excluded = parent.choices[1].media_id;
    let (effective, context) = f
        .repository
        .prepare_refinement_request(
            &f.corpus,
            DiscoveryRefinementRequest {
                continue_evaluation: false,
                request_id: Uuid::new_v4(),
                base_proposal_id: parent.id,
                base_revision: parent_operation.proposal_revision.unwrap(),
                reviewed_media_ids: None,
                scope: DiscoveryRefinementScope::Remaining,
                steering: DiscoverySteering {
                    target: DiscoveryRefinementTarget::Results,
                    instruction:
                        "Keep the reflective tone; vary the rest of the set"
                            .into(),
                },
                keep_media_ids: vec![kept],
                exclude_media_ids: vec![excluded],
            },
        )
        .await
        .unwrap();
    let prepared = runtime
        .prepare_discovery_with_refinement(
            f.corpus.clone(),
            effective,
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
            Some(context),
        )
        .await
        .unwrap();
    let child = runtime.execute_discovery(prepared).await.unwrap();
    assert_eq!(child.choices.len(), 30);
    assert_eq!(
        child.choices.iter().filter(|c| c.media_id == kept).count(),
        1
    );
    assert!(!child.choices.iter().any(|c| c.media_id == excluded));
    assert_eq!(
        child
            .choices
            .iter()
            .find(|c| c.media_id == kept)
            .unwrap()
            .selection_rationale,
        parent
            .choices
            .iter()
            .find(|choice| choice.media_id == kept)
            .unwrap()
            .selection_rationale,
        "A server-retained choice preserves its authored parent reason"
    );
    assert!(
        child
            .choices
            .iter()
            .filter(|c| c.media_id != kept)
            .all(|c| c.selection_rationale.is_some())
    );
    assert_eq!(
        child.query_plan.as_ref().unwrap().hard_filters.min_year,
        Some(2024)
    );
    assert_eq!(
        child.query_plan.as_ref().unwrap().hard_filters.max_year,
        Some(2024)
    );
    assert!(
        child
            .query_plan
            .as_ref()
            .unwrap()
            .hard_filters
            .exclude_media_ids
            .contains(&excluded)
    );
    let operation = f
        .repository
        .operation_for_proposal(&f.corpus, child.id)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(operation.record.proposal.as_ref().unwrap())
            .unwrap(),
        serde_json::to_value(&child).unwrap()
    );
    assert_eq!(
        serde_json::to_value(
            f.repository
                .read(&f.corpus, child.id)
                .await
                .unwrap()
                .proposal
                .unwrap()
        )
        .unwrap(),
        serde_json::to_value(&child).unwrap()
    );
    let baseline_calls = provider.calls();
    let reviewed: Vec<_> = child.choices.iter().map(|c| c.media_id).collect();
    let request = CreateLiveCollectionFromProposalRequest {
        request_id: Uuid::new_v4(),
        authority: operation.authority,
        proposal_id: child.id,
        proposal_revision: operation.proposal_revision.unwrap(),
        evidence_revision: Some(
            child.evaluation.as_ref().unwrap().revision.clone(),
        ),
        reviewed_media_ids: reviewed.clone(),
        rule: operation.rule,
        title: "Reviewed advisory reasons".into(),
        refresh_interval_minutes: 60,
        automatic: false,
        pinned_media_ids: Vec::new(),
        excluded_media_ids: Vec::new(),
    };
    let collections = LiveCollectionRepository::new(pool.clone());
    let receipt = collections
        .create_from_proposal(&f.corpus, request.clone())
        .await
        .unwrap();
    assert_eq!(receipt.members, reviewed);
    assert!(
        collections
            .create_from_proposal(&f.corpus, request)
            .await
            .unwrap()
            .replayed
    );
    assert_eq!(
        collections
            .state(f.owner, receipt.collection_id)
            .await
            .unwrap()
            .members,
        reviewed
    );
    assert_eq!(
        provider.calls(),
        baseline_calls,
        "Stored review and Save must not generate reasons or rerun inference"
    );
    assert_eq!(
        serde_json::to_value(
            f.repository
                .read(&f.corpus, parent.id)
                .await
                .unwrap()
                .proposal
                .unwrap()
        )
        .unwrap(),
        serde_json::to_value(&parent).unwrap(),
        "Refine and Save leave the parent's rationale immutable"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn rationale_annotation_failures_preserve_exact_membership_and_keep_without_correction(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 10).await;
    let kept = f.request.pinned_media_ids[0];
    configure_pipeline(&mut f, 9, true);
    f.request.pinned_media_ids = vec![kept];
    compact_fixture_evidence(&pool, &mut f).await;
    let baseline_provider = PipelineProvider::new(PipelineMode::Normal);
    let baseline_runtime = pipeline_manager(&pool, baseline_provider.clone());
    let baseline = run_pipeline(&f, &baseline_runtime, f.request.clone()).await;
    let provider = PipelineProvider::new(PipelineMode::BadRationales);
    let runtime = pipeline_manager(&pool, provider.clone());
    let mut request = f.request.clone();
    request.request_id = Uuid::new_v4();
    let proposal = run_pipeline(&f, &runtime, request).await;
    assert_eq!(proposal.choices.len(), 9);
    assert!(proposal.evaluation.as_ref().unwrap().complete);
    assert_eq!(
        provider.selection_turns.load(Ordering::Relaxed),
        baseline_provider.selection_turns.load(Ordering::Relaxed)
    );
    assert_eq!(provider.calls(), baseline_provider.calls());
    assert_eq!(provider.rationale_annotations.load(Ordering::Relaxed), 8);
    assert_eq!(
        proposal
            .choices
            .iter()
            .filter(|c| c.media_id == kept)
            .count(),
        1
    );
    assert!(
        proposal
            .choices
            .iter()
            .find(|c| c.media_id == kept)
            .unwrap()
            .selection_rationale
            .is_none()
    );
    let reasons: Vec<_> = proposal
        .choices
        .iter()
        .filter_map(|c| c.selection_rationale.as_ref())
        .collect();
    assert_eq!(reasons.len(), 1);
    assert_eq!(
        reasons[0].text.chars().count(),
        640,
        "Bounds count characters, not UTF-8 bytes"
    );
    assert_eq!(reasons[0].version, 1);
    assert!(proposal.choices.iter().all(|c| c.uncertain == Some(false)));
    let reports = final_validation_reports(&runtime, &proposal, f.owner).await;
    assert_eq!(
        reports.len(),
        baseline_provider.selection_turns.load(Ordering::Relaxed)
    );
    assert!(reports.iter().all(|report| report["rejected_count"] == 0
        && report["missing_keep_count"] == 0));
    assert_eq!(
        proposal
            .choices
            .iter()
            .map(|c| c.media_id)
            .collect::<Vec<_>>(),
        baseline
            .choices
            .iter()
            .map(|c| c.media_id)
            .collect::<Vec<_>>()
    );
    let recovered = f
        .repository
        .operation_for_proposal(&f.corpus, proposal.id)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(recovered.record.proposal.unwrap()).unwrap(),
        serde_json::to_value(&proposal).unwrap()
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn stored_source_handles_require_actual_excerpt_reads_without_paid_selection(
    pool: PgPool,
) {
    for (mode, supported) in [
        (PipelineMode::EvidenceUnread, false),
        (PipelineMode::EvidenceRead, true),
    ] {
        let mut f = fixture(&pool, 4).await;
        configure_pipeline(&mut f, 4, true);
        compact_fixture_evidence(&pool, &mut f).await;
        let provider = PipelineProvider::new(mode);
        let runtime = pipeline_manager(&pool, provider.clone());
        let proposal = run_pipeline(&f, &runtime, f.request.clone()).await;
        assert_eq!(proposal.choices.len(), 4);
        assert_eq!(provider.researches.load(Ordering::SeqCst), 4);
        assert_eq!(provider.classifications.load(Ordering::SeqCst), 4);
        for choice in proposal.choices {
            assert_eq!(choice.selection_rationale.is_some(), supported);
            if let Some(reason) = choice.selection_rationale {
                assert!(!reason.evidence_handles.is_empty());
            }
        }
    }
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn shared_source_dispatch_is_deduplicated_with_exact_per_work_bindings(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 4).await;
    configure_pipeline(&mut f, 4, true);
    compact_fixture_evidence(&pool, &mut f).await;
    let ids: Vec<_> = f
        .repository
        .corpus_window(&f.corpus, &f.request.library_ids, None, false)
        .await
        .unwrap()
        .iter()
        .map(|e| e.evidence.metadata.media_id)
        .collect();
    let provider = PipelineProvider::new(PipelineMode::SharedEvidence);
    *provider.shared_targets.lock().unwrap() = ids.clone();
    let runtime = pipeline_manager(&pool, provider.clone());
    let proposal = run_pipeline(&f, &runtime, f.request.clone()).await;
    assert_eq!(provider.researches.load(Ordering::SeqCst), 1);
    assert_eq!(
        provider.classifications.load(Ordering::SeqCst),
        4,
        "notices={:?} progress={:?}",
        proposal.notices,
        f.repository.read_progress(proposal.id).await.unwrap()
    );
    assert_eq!(proposal.choices.len(), 4);
    let rows = f
        .repository
        .evaluated_for_ids(proposal.id, &ids)
        .await
        .unwrap();
    for row in rows {
        let sources = &row.evidence.details.as_ref().unwrap().research_sources;
        assert_eq!(sources.len(), 1);
        let binding = sources[0].binding.as_ref().unwrap();
        assert_eq!(binding.identity, row.evidence.metadata.media_id);
        assert_eq!(binding.applicable_targets.len(), 4);
        assert!(ids.iter().all(|id| binding.applicable_targets.contains(id)));
        assert_eq!(binding.criteria, vec!["practical"]);
    }
}
