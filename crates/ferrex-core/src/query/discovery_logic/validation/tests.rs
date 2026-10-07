use super::*;

fn complete_plan(count: usize) -> DiscoveryPlanLogic {
    let expression = compile_builder("eq('release_year', 1985)").unwrap();
    let ids: Vec<_> = (0..count)
        .map(|index| format!("filter-{index:02}"))
        .collect();
    DiscoveryPlanLogic {
        result_limit: None,
        deterministic_filters: ids
            .iter()
            .map(|id| DiscoveryDeterministicFilter {
                id: id.clone(),
                expression: expression.clone(),
            })
            .collect(),
        expression: DiscoveryPlanExpression::All {
            expressions: ids
                .iter()
                .map(|id| DiscoveryPlanExpression::Filter { id: id.clone() })
                .collect(),
        },
        clause_mappings: ids
            .iter()
            .map(|id| DiscoveryClauseMapping {
                clause: "works released in the requested year".into(),
                filter_ids: vec![id.clone()],
                criterion_ids: vec![],
            })
            .collect(),
        classification_disposition:
            DiscoveryClassificationDisposition::Deterministic,
    }
}

#[test]
fn missing_mappings_and_unused_logic_are_distinct_bounded_reports_without_dropping_predicates()
 {
    let mut plan = complete_plan(20);
    let valid = plan.clone();
    plan.clause_mappings.truncate(1);
    let error = plan.validate_detailed(&[]).unwrap_err();
    assert_eq!(error.reason, DiscoveryFailureReason::ClauseMappings);
    assert_eq!(error.diagnostics.missing_mapping_count, 19);
    assert_eq!(error.diagnostics.missing_mapping_filter_ids.len(), 16);
    assert_eq!(error.diagnostics.missing_mapping_filter_ids[0], "filter-01");
    assert_eq!(
        error.diagnostics.safe_counts().missing_clause_mappings,
        Some(19)
    );
    assert_eq!(
        plan.validate(&[]).unwrap_err().to_string(),
        error.source.to_string()
    );
    // Repair adds only the missing mappings, retaining all twenty predicates.
    plan.clause_mappings = valid.clause_mappings;
    assert!(plan.validate_detailed(&[]).is_ok());
    if let DiscoveryPlanExpression::All { expressions } = &mut plan.expression {
        expressions.pop();
    }
    let unused = plan.validate_detailed(&[]).unwrap_err();
    assert_eq!(unused.reason, DiscoveryFailureReason::UnusedPredicates);
    assert_eq!(unused.diagnostics.unused_filter_ids, vec!["filter-19"]);
    assert_eq!(unused.diagnostics.unused_predicate_count, 1);
    assert_eq!(plan.deterministic_filters.len(), 20);
}

#[test]
fn unknown_references_and_invalid_structure_keep_source_errors_and_fail_closed()
{
    let mut plan = complete_plan(1);
    plan.expression = DiscoveryPlanExpression::Criterion {
        id: "undefined-quality".into(),
    };
    let unknown = plan.validate_detailed(&[]).unwrap_err();
    assert_eq!(unknown.reason, DiscoveryFailureReason::UnknownPredicates);
    assert_eq!(
        unknown.diagnostics.unknown_criterion_ids,
        vec!["undefined-quality"]
    );
    assert_eq!(unknown.diagnostics.unknown_predicate_count, 1);
    assert_eq!(
        plan.validate(&[]).unwrap_err().to_string(),
        unknown.source.to_string()
    );
    plan = complete_plan(1);
    plan.clause_mappings[0].filter_ids = vec!["undefined-filter".into()];
    let unknown_mapping = plan.validate_detailed(&[]).unwrap_err();
    assert_eq!(
        unknown_mapping.reason,
        DiscoveryFailureReason::UnknownPredicates
    );
    assert_eq!(
        unknown_mapping.diagnostics.unknown_filter_ids,
        vec!["undefined-filter"]
    );
    plan.expression = DiscoveryPlanExpression::Any {
        expressions: vec![],
    };
    assert_eq!(
        plan.validate_detailed(&[]).unwrap_err().reason,
        DiscoveryFailureReason::PlanStructure
    );
}

#[test]
fn unbound_whole_expressions_remain_rejected_and_model_feedback_cannot_expand_public_counts()
 {
    let plan = complete_plan(20);
    let other = compile_builder("eq('release_year', 1986)").unwrap();
    let error = plan
        .validate_expression_bindings_detailed(&[other])
        .unwrap_err();
    assert_eq!(error.reason, DiscoveryFailureReason::UnboundExpression);
    assert_eq!(error.diagnostics.unbound_filter_count, 20);
    assert_eq!(error.diagnostics.unbound_filter_ids.len(), 16);
    assert_eq!(error.diagnostics.safe_counts().unbound_filters, Some(20));
    assert!(
        plan.validate_expression_bindings_detailed(&[plan
            .deterministic_filters[0]
            .expression
            .clone()])
            .is_ok()
    );
    let mut diagnostics = error.diagnostics;
    diagnostics.unbound_filter_ids = vec!["private-model-id".repeat(32); 64];
    let feedback = diagnostics.model_feedback();
    let ids = feedback["unbound_filter_ids"].as_array().unwrap();
    assert_eq!(ids.len(), 16);
    assert!(
        ids.iter()
            .all(|id| id.as_str().unwrap().chars().count() == 64)
    );
    let public = serde_json::to_value(diagnostics.safe_counts()).unwrap();
    assert!(!public.to_string().contains("private-model-id"));
    assert_eq!(public["unbound_filters"], 20);
}
