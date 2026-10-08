use super::*;
use crate::query::discovery_logic::{
    DiscoveryClassificationDisposition, DiscoveryClauseMapping,
    DiscoveryDeterministicFilter, DiscoveryPlanExpression, DiscoveryPlanLogic,
};
use crate::query::expression::compile_builder;
use uuid::Uuid;

fn request() -> DiscoveryRequest {
    DiscoveryRequest {
        request_id: Uuid::new_v4(),
        pipeline: Default::default(),
        prompt: "thoughtful dramatic works".into(),
        library_ids: vec![],
        filters: HardFilters {
            min_year: Some(1990),
            ..Default::default()
        },
        reference_media_ids: vec![],
        pinned_media_ids: vec![],
        target_count: 2,
        use_watch_history: false,
        language: None,
    }
}
fn criterion() -> DiscoverySemanticCriterion {
    DiscoverySemanticCriterion {
        research_recipe: None,
        id: "dramatic-quality".into(),
        question: "Does the work support the requested thoughtful drama?"
            .into(),
        scope: "the complete work".into(),
        positive_criteria: vec!["Thoughtful dramatic roles".into()],
        ..Default::default()
    }
}
fn plan() -> DiscoveryQueryPlan {
    DiscoveryQueryPlan {
        version: 1,
        logic: None,
        explicit_filters: Default::default(),
        hard_filters: Default::default(),
        semantic_criteria: vec![criterion()],
        assumptions: vec![],
        recognized_clauses: vec![],
        conflicts: vec![],
    }
}

#[test]
fn typed_plan_rejections_preserve_missing_semantics_and_immutable_filter_conflicts()
 {
    let request = request();
    let mut omitted = plan();
    omitted.semantic_criteria.clear();
    let missing =
        validate_plan_detailed(omitted.clone(), &request).unwrap_err();
    assert_eq!(missing.reason, DiscoveryFailureReason::MissingSemantics);
    assert_eq!(
        validate_plan(omitted, &request).unwrap_err().to_string(),
        missing.source.to_string()
    );
    let mut conflict = plan();
    conflict.hard_filters.max_year = Some(1980);
    let rejected =
        validate_plan_detailed(conflict.clone(), &request).unwrap_err();
    assert_eq!(rejected.reason, DiscoveryFailureReason::ImmutableFilters);
    assert!(matches!(rejected.source, MediaError::Conflict(_)));
    assert!(matches!(
        validate_plan(conflict, &request),
        Err(MediaError::Conflict(_))
    ));
    let accepted = validate_plan_detailed(plan(), &request).unwrap();
    assert_eq!(accepted.hard_filters.min_year, Some(1990));
    assert!(accepted.hard_filters.available_only);
}

#[test]
fn complete_plan_validation_carries_missing_mapping_diagnostics_without_changing_v2_filters()
 {
    let request = request();
    let mut model_plan = plan();
    model_plan.version = 2;
    model_plan.logic = Some(DiscoveryPlanLogic {
        result_limit: None,
        deterministic_filters: vec![DiscoveryDeterministicFilter {
            id: "date".into(),
            expression: compile_builder("between('release_year', 1990, 2100)")
                .unwrap(),
        }],
        expression: DiscoveryPlanExpression::All {
            expressions: vec![
                DiscoveryPlanExpression::Filter { id: "date".into() },
                DiscoveryPlanExpression::Criterion {
                    id: "dramatic-quality".into(),
                },
            ],
        },
        clause_mappings: vec![DiscoveryClauseMapping {
            clause: "works meeting the retained release date".into(),
            filter_ids: vec!["date".into()],
            criterion_ids: vec![],
        }],
        classification_disposition: DiscoveryClassificationDisposition::Mixed,
    });
    let failed =
        validate_plan_detailed(model_plan.clone(), &request).unwrap_err();
    assert_eq!(failed.reason, DiscoveryFailureReason::ClauseMappings);
    assert_eq!(
        failed.diagnostics.missing_mapping_criterion_ids,
        vec!["dramatic-quality"]
    );
    assert_eq!(
        failed.diagnostics.safe_counts().missing_clause_mappings,
        Some(1)
    );
    model_plan.logic.as_mut().unwrap().clause_mappings.push(
        DiscoveryClauseMapping {
            clause: "thoughtful dramatic works".into(),
            filter_ids: vec![],
            criterion_ids: vec!["dramatic-quality".into()],
        },
    );
    let accepted = validate_plan_detailed(model_plan, &request).unwrap();
    assert_eq!(accepted.hard_filters.min_year, request.filters.min_year);
    assert_eq!(accepted.explicit_filters.min_year, request.filters.min_year);
    assert_eq!(accepted.semantic_criteria.len(), 1);
    assert!(
        accepted
            .logic
            .unwrap()
            .validate(&accepted.semantic_criteria)
            .is_ok()
    );
}
