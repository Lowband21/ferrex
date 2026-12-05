use super::*;
use crate::application::discovery_refinement::DiscoveryRuleRequest;
use crate::{
    api::types::{lab::HardFilters, semantic_discovery::*},
    query::expression::compile_builder,
};

fn request() -> DiscoveryRequest {
    DiscoveryRequest {
        request_id: Uuid::from_u128(1),
        pipeline: DiscoveryPipelineOptions::default(),
        prompt: "Lighthearted adventure films with clever heroes".into(),
        library_ids: vec![],
        filters: HardFilters {
            available_only: true,
            ..Default::default()
        },
        reference_media_ids: vec![],
        pinned_media_ids: vec![],
        target_count: 8,
        use_watch_history: false,
        language: None,
    }
}

fn obligations() -> Obligations {
    let mut rule = DiscoveryRule::from_request(&request());
    rule.steering = vec![
        DiscoverySteering {
            target: DiscoveryRefinementTarget::Results,
            instruction: "Prefer high-energy science-fiction adventures".into(),
        },
        DiscoverySteering {
            target: DiscoveryRefinementTarget::Results,
            instruction: "Favor clever teamwork".into(),
        },
    ];
    let effective = rule.to_request(Uuid::from_u128(2)).unwrap();
    let intent = target_binding::model_intent(&effective, &[]).unwrap();
    Obligations::for_intent(&intent).unwrap()
}

fn movie_filter() -> QueryExpression {
    compile_builder("eq('media_kind','movie')").unwrap()
}

fn metadata_plan() -> Value {
    let mut filters = serde_json::to_value(request().filters).unwrap();
    filters["genres_all"] = json!([]);
    json!({"version":4,"explicit_filters":filters,"hard_filters":filters,
        "semantic_criteria":[],"assumptions":[],"recognized_clauses":[],"conflicts":[],
        "logic":{"result_limit":null,"classification_disposition":"deterministic",
            "deterministic_filters":[{"id":"movies","expression":movie_filter()}],
            "expression":{"op":"filter","id":"movies"},
            "clause_mappings":[{"clause":"films","filter_ids":["movies"],"criterion_ids":[]}]}})
}

fn semantic_plan() -> Value {
    let mut plan = metadata_plan();
    plan["semantic_criteria"] = json!([{
        "id":"fit","question":"How well does this exact work support the requested preferences?",
        "scope":"the individual work","positive_criteria":["Requested story qualities"],
        "negative_criteria":[],"required_fields":["description"],
        "research_recipe":{"version":2,"kind":"interpretive",
            "question":"What supports these story qualities in this work?",
            "required_evidence":["Story and tone evidence"],"scope":"the individual work",
            "requires_external_evidence":false,"shared_targets":[],"obvious_gap_fields":[]}
    }]);
    plan["logic"]["classification_disposition"] = json!("mixed");
    plan["logic"]["expression"] = json!({"op":"all","expressions":[
        {"op":"filter","id":"movies"},{"op":"criterion","id":"fit"}]});
    // Paraphrased coverage is valid; no prose equality or keyword heuristic.
    plan["logic"]["clause_mappings"] = json!([
        {"clause":"films","filter_ids":["movies"],"criterion_ids":[],
            "source_refs":["original_intent"]},
        {"clause":"Energetic speculative journeys, solved together",
            "filter_ids":[],"criterion_ids":["fit"],
            "source_refs":["steering:0","steering:1"]}
    ]);
    plan
}

fn validate(
    plan: &Value,
    coverage: &Obligations,
) -> std::result::Result<
    planner_feedback::ValidatedDraft,
    planner_feedback::Rejection,
> {
    planner_feedback::validate_draft(
        Some(&plan.to_string()),
        &request(),
        &[movie_filter()],
        &Default::default(),
        coverage,
    )
    .unwrap()
}

fn rejected(
    plan: &Value,
    coverage: &Obligations,
) -> planner_feedback::Rejection {
    match validate(plan, coverage) {
        Err(rejected) => rejected,
        Ok(_) => panic!("Incomplete intent coverage accepted"),
    }
}

#[test]
fn captured_movie_only_plan_and_filter_only_claims_cannot_cover_semantic_steering()
 {
    let coverage = obligations();
    let mut plan = metadata_plan();
    let failure = rejected(&plan, &coverage);
    assert_eq!(failure.reason, DiscoveryFailureReason::MissingSemantics);
    assert_eq!(
        failure.feedback["intent_coverage"]["missing_source_refs"],
        json!(["original_intent", "steering:0", "steering:1"])
    );
    plan["logic"]["clause_mappings"][0]["source_refs"] =
        json!(coverage.source_refs());
    let failure = rejected(&plan, &coverage);
    assert_eq!(failure.reason, DiscoveryFailureReason::MissingSemantics);
    assert_eq!(
        failure.feedback["intent_coverage"]["missing_source_refs"],
        json!(["steering:0", "steering:1"])
    );
    assert_eq!(failure.audit(0, 8, true)["repair_available"], true);
    assert!(
        !failure
            .audit(0, 8, true)
            .to_string()
            .contains("science-fiction")
    );
}

#[test]
fn each_admitted_step_and_original_intent_require_bound_predicates() {
    let coverage = obligations();
    let mut plan = semantic_plan();
    plan["logic"]["clause_mappings"][1]["source_refs"] = json!(["steering:0"]);
    let failure = rejected(&plan, &coverage);
    assert_eq!(failure.reason, DiscoveryFailureReason::MissingSemantics);
    assert_eq!(
        failure.feedback["intent_coverage"]["missing_source_refs"],
        json!(["steering:1"])
    );
    plan = semantic_plan();
    plan["logic"]["clause_mappings"][0]["source_refs"] = json!([]);
    assert_eq!(
        rejected(&plan, &coverage).reason,
        DiscoveryFailureReason::ClauseMappings
    );
}

#[test]
fn valid_private_coverage_is_retained_in_audit_without_changing_canonical_wire()
{
    let coverage = obligations();
    let wire = semantic_plan();
    let validated =
        validate(&wire, &coverage).unwrap_or_else(|r| panic!("{:?}", r.reason));
    let audit = validated.intent_coverage.unwrap();
    assert_eq!(
        audit["query_plan_revision"],
        canonical_hash(&validated.plan).unwrap()
    );
    assert_eq!(audit["bindings"][0]["filter_indices"], json!([0]));
    assert_eq!(audit["bindings"][1]["criterion_indices"], json!([0]));
    assert_eq!(audit["bindings"][2]["criterion_indices"], json!([0]));
    let public = serde_json::to_value(&validated.plan).unwrap();
    assert!(!public.to_string().contains("source_refs"));
    assert!(!audit.to_string().contains("speculative"));
    let decoded: DiscoveryQueryPlan =
        serde_json::from_value(public.clone()).unwrap();
    assert_eq!(
        canonical_hash(&decoded).unwrap(),
        canonical_hash(&validated.plan).unwrap()
    );
    let mut unknown_field = public;
    unknown_field["logic"]["clause_mappings"][0]["source_refs"] =
        json!(["original_intent"]);
    assert!(
        serde_json::from_value::<DiscoveryQueryPlan>(unknown_field).is_err(),
        "Published DTO unknown-field validation remains strict"
    );
}

#[test]
fn invented_source_refs_and_unused_criteria_do_not_satisfy_coverage() {
    let coverage = obligations();
    let mut plan = semantic_plan();
    plan["logic"]["clause_mappings"][1]["source_refs"] =
        json!(["invented-request-clause"]);
    assert_eq!(
        rejected(&plan, &coverage).reason,
        DiscoveryFailureReason::PlanSchema
    );
    plan = semantic_plan();
    plan["logic"]["expression"] = json!({"op":"filter","id":"movies"});
    assert!(
        validate(&plan, &coverage).is_err(),
        "A declared but unused criterion cannot count"
    );
}

#[test]
fn genuine_initial_metadata_only_planning_keeps_its_existing_contract() {
    let mut request = request();
    request.prompt = "films".into();
    let intent = target_binding::model_intent(&request, &[]).unwrap();
    assert_eq!(serde_json::to_value(&intent).unwrap(), json!("films"));
    let coverage = Obligations::for_intent(&intent).unwrap();
    let validated = planner_feedback::validate_draft(
        Some(&metadata_plan().to_string()),
        &request,
        &[movie_filter()],
        &Default::default(),
        &coverage,
    )
    .unwrap()
    .unwrap_or_else(|r| panic!("{:?}", r.reason));
    assert!(validated.plan.semantic_criteria.is_empty());
    assert!(validated.intent_coverage.is_none());
    assert!(coverage.packet().is_null());
    assert_eq!(coverage.schema(), plan_schema());
}
