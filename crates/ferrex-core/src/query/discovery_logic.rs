//! Branch-preserving discovery plans. Deterministic and semantic clauses retain
//! their original Boolean scope throughout retrieval and classification.
mod credit_scope;
mod media_kind_clauses;
use super::expression::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryDeterministicFilter {
    pub id: String,
    pub expression: QueryExpression,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum DiscoveryPlanExpression {
    All { expressions: Vec<Self> },
    Any { expressions: Vec<Self> },
    Not { expression: Box<Self> },
    Filter { id: String },
    Criterion { id: String },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryClauseMapping {
    pub clause: String,
    pub filter_ids: Vec<String>,
    pub criterion_ids: Vec<String>,
}
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryClassificationDisposition {
    Deterministic,
    #[default]
    Semantic,
    Mixed,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryPlanLogic {
    /// Explicit user-requested limit only. None returns every qualifying match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_limit: Option<usize>,
    pub deterministic_filters: Vec<DiscoveryDeterministicFilter>,
    pub expression: DiscoveryPlanExpression,
    pub clause_mappings: Vec<DiscoveryClauseMapping>,
    pub classification_disposition: DiscoveryClassificationDisposition,
}
#[derive(Debug, Clone)]
pub struct DiscoveryLogicEvaluation {
    pub truth: TruthValue,
    /// True means the complete expression is already satisfied without a model.
    pub deterministic_match: bool,
    /// Only unresolved criteria in branches which can still change the outcome.
    pub pending_criteria: BTreeSet<String>,
    pub matched_facts: Vec<String>,
    pub missing_fields: BTreeSet<QueryField>,
}
impl DiscoveryPlanLogic {
    /// Bind a fresh planner response to complete expressions returned by its
    /// successful compiler or preview tools. The caller owns this session's
    /// accepted expressions; model-authored JSON is not an acceptance receipt.
    ///
    /// Exact typed structure is intentional: a rewrite may change a range,
    /// negation, or same-credit scope even when all predicates remain valid.
    /// A legitimate rewrite can be previewed and then copied unchanged. This
    /// does not reinterpret prose or claim equivalence from finite catalog hits.
    pub fn validate_expression_bindings(
        &self,
        accepted: &[QueryExpression],
    ) -> Result<(), QueryValidationError> {
        for filter in &self.deterministic_filters {
            if !accepted.contains(&filter.expression) {
                return Err(QueryValidationError(format!(
                    "Unbound deterministic filter {:?}: copy the complete expression returned by compile_query or expression_preview unchanged; preview a new expression before finalizing",
                    filter.id,
                )));
            }
        }
        Ok(())
    }

    pub fn validate(
        &self,
        criteria:&[crate::api::types::semantic_discovery::DiscoverySemanticCriterion],
    ) -> Result<(), QueryValidationError> {
        let fail = |s: &str| QueryValidationError(s.into());
        if self
            .result_limit
            .is_some_and(|limit| !(1..=100_000).contains(&limit))
        {
            return Err(fail("Explicit result limit must be 1 to 100000"));
        }
        if self.deterministic_filters.len() > 128
            || self.clause_mappings.len() > 128
        {
            return Err(fail("Plan has too many filters or mappings"));
        }
        let mut filters = BTreeSet::new();
        for f in &self.deterministic_filters {
            if f.id.is_empty()
                || f.id.len() > 64
                || !filters.insert(f.id.as_str())
            {
                return Err(fail(
                    "Filter identities must be distinct and bounded",
                ));
            }
            f.expression.validate()?;
        }
        let criteria: BTreeSet<_> =
            criteria.iter().map(|c| c.id.as_str()).collect();
        let mut used_filters = BTreeSet::new();
        let mut used_criteria = BTreeSet::new();
        let mut nodes = 0;
        self.expression.validate_at(
            0,
            &mut nodes,
            &filters,
            &criteria,
            &mut used_filters,
            &mut used_criteria,
        )?;
        if filters != used_filters || criteria != used_criteria {
            return Err(fail(
                "Every filter and criterion must appear in complete plan logic",
            ));
        }
        let mut mapped_filters = BTreeSet::new();
        let mut mapped_criteria = BTreeSet::new();
        for m in &self.clause_mappings {
            if m.clause.trim().is_empty()
                || m.clause.len() > 2048
                || (m.filter_ids.is_empty() && m.criterion_ids.is_empty())
            {
                return Err(fail(
                    "Every clause mapping requires text and a predicate",
                ));
            }
            for id in &m.filter_ids {
                if !filters.contains(id.as_str()) {
                    return Err(fail("Clause references unknown filter"));
                }
                mapped_filters.insert(id.as_str());
            }
            for id in &m.criterion_ids {
                if !criteria.contains(id.as_str()) {
                    return Err(fail("Clause references unknown criterion"));
                }
                mapped_criteria.insert(id.as_str());
            }
        }
        if mapped_filters != filters || mapped_criteria != criteria {
            return Err(fail("Every predicate requires a clause mapping"));
        }
        let expected = if criteria.is_empty() {
            DiscoveryClassificationDisposition::Deterministic
        } else if filters.is_empty() {
            DiscoveryClassificationDisposition::Semantic
        } else {
            DiscoveryClassificationDisposition::Mixed
        };
        if self.classification_disposition != expected {
            return Err(fail(
                "Classification disposition disagrees with plan predicates",
            ));
        }
        Ok(())
    }
    /// Whether at least one complete deterministic branch remains eligible.
    /// Semantic leaves are left for explicit review; they neither fill missing
    /// deterministic facts nor turn a failed deterministic predicate into a hit.
    /// This does not assert that the semantic criteria themselves are satisfied.
    pub fn has_supported_deterministic_branch(
        &self,
        metadata: &QueryMetadata,
    ) -> bool {
        let filters: BTreeMap<_, _> = self
            .deterministic_filters
            .iter()
            .map(|filter| {
                (
                    filter.id.as_str(),
                    filter.expression.evaluate(metadata).truth,
                )
            })
            .collect();
        self.expression.supports_reviewed_branch(&filters, false)
    }
    pub fn evaluate(
        &self,
        metadata: &QueryMetadata,
        semantic_answers: &BTreeMap<String, TruthValue>,
    ) -> DiscoveryLogicEvaluation {
        let filters: BTreeMap<_, _> = self
            .deterministic_filters
            .iter()
            .map(|f| (f.id.as_str(), f.expression.evaluate(metadata)))
            .collect();
        let mut evaluation =
            self.expression.evaluate(&filters, semantic_answers);
        evaluation.deterministic_match =
            self.expression.evaluate(&filters, &BTreeMap::new()).truth
                == TruthValue::True;
        evaluation
    }
}
impl DiscoveryPlanExpression {
    fn supports_reviewed_branch(
        &self,
        filters: &BTreeMap<&str, TruthValue>,
        negated: bool,
    ) -> bool {
        match self {
            Self::All { expressions } if !negated => {
                expressions.iter().all(|expression| {
                    expression.supports_reviewed_branch(filters, false)
                })
            }
            Self::Any { expressions } if negated => {
                expressions.iter().all(|expression| {
                    expression.supports_reviewed_branch(filters, true)
                })
            }
            Self::All { expressions } | Self::Any { expressions } => {
                expressions.iter().any(|expression| {
                    expression.supports_reviewed_branch(filters, negated)
                })
            }
            Self::Not { expression } => {
                expression.supports_reviewed_branch(filters, !negated)
            }
            Self::Filter { id } => {
                filters.get(id.as_str())
                    == Some(&if negated {
                        TruthValue::False
                    } else {
                        TruthValue::True
                    })
            }
            Self::Criterion { .. } => true,
        }
    }
    fn validate_at<'a>(
        &'a self,
        depth: usize,
        nodes: &mut usize,
        filters: &BTreeSet<&'a str>,
        criteria: &BTreeSet<&'a str>,
        used_filters: &mut BTreeSet<&'a str>,
        used_criteria: &mut BTreeSet<&'a str>,
    ) -> Result<(), QueryValidationError> {
        *nodes += 1;
        let fail = |s: &str| QueryValidationError(s.into());
        if depth > 16 || *nodes > 256 {
            return Err(fail("Plan logic exceeds complexity bounds"));
        }
        match self {
            Self::All { expressions } | Self::Any { expressions } => {
                if expressions.is_empty() || expressions.len() > 64 {
                    return Err(fail("Empty or oversized Boolean plan group"));
                }
                for e in expressions {
                    e.validate_at(
                        depth + 1,
                        nodes,
                        filters,
                        criteria,
                        used_filters,
                        used_criteria,
                    )?;
                }
            }
            Self::Not { expression } => expression.validate_at(
                depth + 1,
                nodes,
                filters,
                criteria,
                used_filters,
                used_criteria,
            )?,
            Self::Filter { id } => {
                if !filters.contains(id.as_str()) {
                    return Err(fail("Logic references unknown filter"));
                }
                used_filters.insert(id);
            }
            Self::Criterion { id } => {
                if !criteria.contains(id.as_str()) {
                    return Err(fail("Logic references unknown criterion"));
                }
                used_criteria.insert(id);
            }
        }
        Ok(())
    }
    fn evaluate(
        &self,
        filters: &BTreeMap<&str, QueryEvaluation>,
        answers: &BTreeMap<String, TruthValue>,
    ) -> DiscoveryLogicEvaluation {
        let empty = |truth| DiscoveryLogicEvaluation {
            truth,
            deterministic_match: false,
            pending_criteria: BTreeSet::new(),
            matched_facts: vec![],
            missing_fields: BTreeSet::new(),
        };
        match self {
            Self::Filter { id } => match filters.get(id.as_str()) {
                Some(f) => DiscoveryLogicEvaluation {
                    truth: f.truth,
                    deterministic_match: false,
                    pending_criteria: BTreeSet::new(),
                    matched_facts: f.matched_facts.clone(),
                    missing_fields: f.missing_fields.clone(),
                },
                None => empty(TruthValue::Unknown),
            },
            Self::Criterion { id } => {
                let truth =
                    answers.get(id).copied().unwrap_or(TruthValue::Unknown);
                let mut result = empty(truth);
                if truth == TruthValue::Unknown {
                    result.pending_criteria.insert(id.clone());
                }
                result
            }
            Self::Not { expression } => {
                let mut result = expression.evaluate(filters, answers);
                result.truth = result.truth.negate();
                result.matched_facts.clear();
                result
            }
            Self::All { expressions } | Self::Any { expressions } => {
                let children: Vec<_> = expressions
                    .iter()
                    .map(|e| e.evaluate(filters, answers))
                    .collect();
                let truth = if matches!(self, Self::All { .. }) {
                    TruthValue::all(children.iter().map(|c| c.truth))
                } else {
                    TruthValue::any(children.iter().map(|c| c.truth))
                };
                let mut result = empty(truth);
                for child in children {
                    if truth == TruthValue::Unknown
                        && child.truth == TruthValue::Unknown
                    {
                        result.pending_criteria.extend(child.pending_criteria);
                        result.missing_fields.extend(child.missing_fields);
                    }
                    if child.truth == TruthValue::True {
                        result.matched_facts.extend(child.matched_facts);
                    }
                }
                result
            }
        }
    }
}
/// Production planner schema. Rust validation additionally checks typed values,
/// reference integrity, scope, disposition, and bounded tree complexity.
pub fn query_plan_json_schema() -> serde_json::Value {
    use serde_json::json;
    let mut schema = super::expression::expression_json_schema();
    schema.as_object_mut().unwrap().remove("$ref");
    schema["$defs"]["plan_expression"] = json!({"anyOf":[
        {"type":"object","properties":{"op":{"type":"string","enum":["all","any"]},"expressions":{"type":"array","minItems":1,"maxItems":64,"items":{"$ref":"#/$defs/plan_expression"}}},"required":["op","expressions"],"additionalProperties":false},
        {"type":"object","properties":{"op":{"type":"string","const":"not"},"expression":{"$ref":"#/$defs/plan_expression"}},"required":["op","expression"],"additionalProperties":false},
        {"type":"object","properties":{"op":{"type":"string","enum":["filter","criterion"]},"id":{"type":"string","minLength":1,"maxLength":64}},"required":["op","id"],"additionalProperties":false}
    ]});
    let mut evidence_fields =
        schema["$defs"]["field"]["enum"].as_array().unwrap().clone();
    evidence_fields.extend([json!("cast"), json!("crew")]);
    schema["$defs"]["required_field"] =
        json!({"type":"string","enum":evidence_fields});
    let strings = json!({"type":"array","items":{"type":"string"}});
    let hard = json!({"type":"object","properties":{"media_kinds":{"type":"array","items":{"type":"string","enum":["movie","series"]}},"genres_any":strings,"genres_all":strings,"min_year":{"type":["integer","null"]},"max_year":{"type":["integer","null"]},"max_runtime_minutes":{"type":["integer","null"]},"exclude_media_ids":{"type":"array","items":{"anyOf":[{"type":"object","properties":{"Movie":{"type":"string","format":"uuid"}},"required":["Movie"],"additionalProperties":false},{"type":"object","properties":{"Series":{"type":"string","format":"uuid"}},"required":["Series"],"additionalProperties":false}]}},"available_only":{"type":"boolean"}},"required":["media_kinds","genres_any","genres_all","min_year","max_year","max_runtime_minutes","exclude_media_ids","available_only"],"additionalProperties":false});
    schema["type"] = json!("object");
    schema["properties"] = json!({
        "version":{"type":"integer","const":2},"explicit_filters":hard,"hard_filters":hard,
        "semantic_criteria":{"type":"array","maxItems":8,"items":{"type":"object","properties":{"id":{"type":"string"},"question":{"type":"string"},"scope":{"type":"string","minLength":1},"positive_criteria":strings,"negative_criteria":strings,"required_fields":{"type":"array","items":{"$ref":"#/$defs/required_field"}}},"required":["id","question","scope","positive_criteria","negative_criteria","required_fields"],"additionalProperties":false}},
        "assumptions":{"type":"array","items":{"type":"object","properties":{"id":{"type":"string"},"interpretation":{"type":"string"}},"required":["id","interpretation"],"additionalProperties":false}},
        "recognized_clauses":strings,"conflicts":strings,
        "logic":{"type":"object","properties":{
            "result_limit":{"type":["integer","null"],"minimum":1,"maximum":100000},
            "classification_disposition":{"type":"string","enum":["deterministic","semantic","mixed"]},
            "deterministic_filters":{"type":"array","maxItems":128,"items":{"type":"object","properties":{"id":{"type":"string"},"expression":{"$ref":"#/$defs/expression"}},"required":["id","expression"],"additionalProperties":false}},
            "expression":{"$ref":"#/$defs/plan_expression"},
            "clause_mappings":{"type":"array","items":{"type":"object","properties":{"clause":{"type":"string"},"filter_ids":strings,"criterion_ids":strings},"required":["clause","filter_ids","criterion_ids"],"additionalProperties":false}}
        },"required":["result_limit","deterministic_filters","expression","clause_mappings","classification_disposition"],"additionalProperties":false}
    });
    schema["required"] = json!([
        "version",
        "explicit_filters",
        "hard_filters",
        "semantic_criteria",
        "assumptions",
        "recognized_clauses",
        "conflicts",
        "logic"
    ]);
    schema["additionalProperties"] = json!(false);
    schema
}

#[cfg(test)]
mod binding_tests {
    use super::*;

    fn plan(expression: QueryExpression) -> DiscoveryPlanLogic {
        DiscoveryPlanLogic {
            result_limit: None,
            deterministic_filters: vec![DiscoveryDeterministicFilter {
                id: "requested_interval".into(),
                expression,
            }],
            expression: DiscoveryPlanExpression::Filter {
                id: "requested_interval".into(),
            },
            clause_mappings: vec![DiscoveryClauseMapping {
                clause: "works in the requested inclusive interval".into(),
                filter_ids: vec!["requested_interval".into()],
                criterion_ids: vec![],
            }],
            classification_disposition:
                DiscoveryClassificationDisposition::Deterministic,
        }
    }

    #[test]
    fn inclusive_interval_cannot_be_rewritten_to_endpoint_equalities() {
        let compiled = compile_builder(
            "between('release_date', '1970-01-01', '1979-12-31')",
        )
        .unwrap();
        let rewritten = compile_builder(
            "eq('release_date', '1970-01-01') or eq('release_date', '1979-12-31')",
        )
        .unwrap();
        let mut metadata = QueryMetadata::default();
        metadata.known(
            QueryField::ReleaseDate,
            vec![QueryValue::Date("1975-06-15".into())],
        );
        assert_eq!(compiled.evaluate(&metadata).truth, TruthValue::True);
        assert_eq!(rewritten.evaluate(&metadata).truth, TruthValue::False);
        let changed = plan(rewritten);
        changed.validate(&[]).unwrap();
        let error = changed
            .validate_expression_bindings(std::slice::from_ref(&compiled))
            .unwrap_err();
        assert!(error.0.contains("requested_interval"));
        assert!(error.0.contains("expression_preview"));
        plan(compiled.clone())
            .validate_expression_bindings(&[compiled])
            .unwrap();
    }

    #[test]
    fn binding_requires_the_complete_filter_not_accepted_fragments() {
        let actor = compile_builder("credit(person=7, kind='cast')").unwrap();
        let excluded = compile_builder("not eq('genre', 'Horror')").unwrap();
        let expression = QueryExpression::All {
            expressions: vec![actor.clone(), excluded.clone()],
        };
        let logic = plan(expression.clone());
        assert!(logic.validate_expression_bindings(&[]).is_err());
        assert!(
            logic
                .validate_expression_bindings(&[actor, excluded])
                .is_err()
        );
        // A directly authored typed expression remains supported after its
        // successful preview has returned this complete expression.
        logic
            .validate_expression_bindings(std::slice::from_ref(&expression))
            .unwrap();
        let mut changed = expression;
        let QueryExpression::All { expressions } = &mut changed else {
            unreachable!()
        };
        expressions[0] =
            compile_builder("credit(person=8, kind='cast')").unwrap();
        assert!(
            plan(changed)
                .validate_expression_bindings(&[logic.deterministic_filters[0]
                    .expression
                    .clone()])
                .is_err()
        );
    }

    #[test]
    fn purely_semantic_plan_needs_no_deterministic_binding() {
        let logic = DiscoveryPlanLogic {
            result_limit: None,
            deterministic_filters: vec![],
            expression: DiscoveryPlanExpression::Criterion {
                id: "quality".into(),
            },
            clause_mappings: vec![DiscoveryClauseMapping {
                clause: "requested quality".into(),
                filter_ids: vec![],
                criterion_ids: vec!["quality".into()],
            }],
            classification_disposition:
                DiscoveryClassificationDisposition::Semantic,
        };
        logic.validate_expression_bindings(&[]).unwrap();
    }
}
