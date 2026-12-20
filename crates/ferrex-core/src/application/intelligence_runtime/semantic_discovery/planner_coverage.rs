//! Private authoring bindings for server-admitted semantic refinement. Published
//! and stored plans retain the canonical DTO; the audit receipt retains coverage.
use super::*;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Obligations {
    steering_count: usize,
    intent_revision: String,
}

#[derive(serde::Serialize)]
struct SourceBinding {
    source_ref: String,
    clause_mapping_indices: Vec<usize>,
    filter_indices: Vec<usize>,
    criterion_indices: Vec<usize>,
}

pub(super) struct Receipt {
    intent_revision: String,
    bindings: Vec<SourceBinding>,
}

impl Receipt {
    pub fn audit(&self, plan: &DiscoveryQueryPlan) -> Result<Value> {
        // Only server-owned references, numeric indices and digests enter audit.
        // Indices address the exact canonical plan bound by this digest.
        Ok(json!({"version":1,"intent_revision":self.intent_revision,
            "query_plan_revision":canonical_hash(plan)?,"bindings":self.bindings}))
    }
}

impl Obligations {
    pub fn for_intent(intent: &target_binding::BoundIntent) -> Result<Self> {
        if intent.steering_count == 0 {
            return Ok(Self::default());
        }
        // Continue and typed plan edits reuse their accepted plan, outside fresh
        // planning. The validated intent also covers saved rules executed with
        // no interactive refinement context. Prose is never reclassified here.
        Ok(Self {
            steering_count: intent.steering_count,
            intent_revision: canonical_hash(&(1, intent))?,
        })
    }

    fn source_refs(&self) -> Vec<String> {
        if self.steering_count == 0 {
            return Vec::new();
        }
        std::iter::once("original_intent".to_owned())
            .chain((0..self.steering_count).map(|i| format!("steering:{i}")))
            .collect()
    }

    pub fn packet(&self) -> Value {
        let sources: Vec<_> = self
            .source_refs()
            .into_iter()
            .enumerate()
            .map(|(index, source_ref)| {
                json!({"ref":source_ref,"requires_semantic_criterion":index>0})
            })
            .collect();
        if sources.is_empty() {
            return Value::Null;
        }
        json!({"version":1,"sources":sources,"instruction":
            "Bind each source ref in logic.clause_mappings[].source_refs. Account for original_intent with actual used predicates. Each admitted semantic steering step must bind to actual used semantic criteria; a catalog filter or an already retained Keep cannot replace it. Preserve soft preferences as model judgments, not hard catalog proxies. Criteria may combine instructions without forcing independent Boolean requirements. Copy meaningful complete clause fragments for review. These structural bindings do not prove interpretation correctness."})
    }

    pub fn schema(&self) -> Value {
        let mut schema = plan_schema();
        if self.steering_count > 0 {
            schema["properties"]["logic"]["properties"]["clause_mappings"]["items"]
                ["properties"]["source_refs"] = json!({
                "type":"array","maxItems":9,
                "items":{"type":"string","enum":self.source_refs()},
                "description":"Private server-issued intent refs covered by this mapping. Semantic steering refs require used criterion_ids."
            });
        }
        schema
    }

    /// Consume only schema-checked private authoring metadata. Canonical plan
    /// deserialization remains strict, including unknown-field rejection.
    pub fn project(&self, mut value: Value) -> (Value, Vec<Vec<String>>) {
        let mut bindings = Vec::new();
        if self.steering_count > 0
            && let Some(mappings) =
                value["logic"]["clause_mappings"].as_array_mut()
        {
            for mapping in mappings {
                let refs = mapping
                    .as_object_mut()
                    .and_then(|mapping| mapping.remove("source_refs"));
                bindings.push(
                    refs.as_ref()
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect(),
                );
            }
        }
        (value, bindings)
    }

    /// Called after the canonical validator has verified that every mapped ID
    /// exists and every declared criterion is used by the executable expression.
    /// This checks accounting, without interpreting or comparing English prose.
    pub fn validate(
        &self,
        plan: &DiscoveryQueryPlan,
        refs: &[Vec<String>],
    ) -> std::result::Result<Option<Receipt>, planner_feedback::Rejection> {
        self.validate_bindings(plan, refs, |_| true)
    }

    pub fn compiled(
        &self,
        plan: &DiscoveryQueryPlan,
        indices: &[Vec<usize>],
        intent: &target_binding::BoundIntent,
    ) -> std::result::Result<Option<Receipt>, planner_feedback::Rejection> {
        let refs = self.source_refs();
        let global_edit = intent.packet["semantic_steering"]
            .as_array()
            .and_then(|steps| steps.last())
            .is_some_and(|step| step["target"]["kind"] == "results");
        let mut mappings = Vec::new();
        for sources in indices {
            if global_edit && !sources.contains(&self.steering_count) {
                return Err(planner_feedback::Rejection::new(
                    DiscoveryFailureReason::ClauseMappings,
                    "A branch ignored the latest edit. Return the current alternatives only and include the latest source number on each. Drop obsolete alternatives.",
                ));
            }
            if sources.is_empty()
                || sources.iter().any(|i| *i > self.steering_count)
            {
                return Err(planner_feedback::Rejection::new(
                    DiscoveryFailureReason::ClauseMappings,
                    "Use only the supplied source numbers, starting at 0",
                ));
            }
            mappings.push(
                sources
                    .iter()
                    .filter_map(|i| refs.get(*i).cloned())
                    .collect(),
            );
        }
        // A results-level correction can be entirely structural, e.g. a
        // tighter year range. Title/quality instructions still require meaning.
        self.validate_bindings(plan, &mappings, |index| {
            intent.packet["semantic_steering"][index]["target"]["kind"]
                != "results"
        })
    }

    fn validate_bindings(
        &self,
        plan: &DiscoveryQueryPlan,
        refs: &[Vec<String>],
        requires_criterion: impl Fn(usize) -> bool,
    ) -> std::result::Result<Option<Receipt>, planner_feedback::Rejection> {
        if self.steering_count == 0 {
            return Ok(None);
        }
        let mut bindings = Vec::new();
        let mut missing = Vec::new();
        for (source_index, source_ref) in
            self.source_refs().into_iter().enumerate()
        {
            let mut mapping_indices = Vec::new();
            let mut filters = BTreeSet::new();
            let mut criteria = BTreeSet::new();
            if let Some(logic) = &plan.logic {
                for (index, mapping) in logic.clause_mappings.iter().enumerate()
                {
                    if !refs.get(index).is_some_and(|r| r.contains(&source_ref))
                    {
                        continue;
                    }
                    mapping_indices.push(index);
                    filters.extend(
                        logic
                            .deterministic_filters
                            .iter()
                            .enumerate()
                            .filter(|(_, f)| mapping.filter_ids.contains(&f.id))
                            .map(|(index, _)| index),
                    );
                    criteria.extend(
                        plan.semantic_criteria
                            .iter()
                            .enumerate()
                            .filter(|(_, c)| {
                                mapping.criterion_ids.contains(&c.id)
                            })
                            .map(|(index, _)| index),
                    );
                }
            }
            if (filters.is_empty() && criteria.is_empty())
                || (source_index > 0
                    && requires_criterion(source_index - 1)
                    && criteria.is_empty())
            {
                missing.push(source_ref.clone());
            }
            bindings.push(SourceBinding {
                source_ref,
                clause_mapping_indices: mapping_indices,
                filter_indices: filters.into_iter().collect(),
                criterion_indices: criteria.into_iter().collect(),
            });
        }
        if !missing.is_empty() {
            let semantic_missing =
                missing.iter().any(|s| s != "original_intent");
            let mut rejection = planner_feedback::Rejection::new(
                if semantic_missing {
                    DiscoveryFailureReason::MissingSemantics
                } else {
                    DiscoveryFailureReason::ClauseMappings
                },
                "Admitted intent sources lack executable clause coverage",
            );
            rejection.counts.missing_clause_mappings =
                Some(missing.len() as u16);
            rejection.feedback["intent_coverage"] = json!({
                "version":1,"missing_source_refs":missing,
                "instruction":"Repair clause mappings with server-issued source_refs. Every semantic steering instruction requires actual used criterion_ids; original_intent requires used filters or criteria. Preserve the whole requested meaning and soft preference strength; do not replace it with Keep retention, hard catalog proxies or dummy criteria."
            });
            return Err(rejection);
        }
        Ok(Some(Receipt {
            intent_revision: self.intent_revision.clone(),
            bindings,
        }))
    }
}

#[cfg(test)]
#[path = "planner_coverage_tests.rs"]
mod tests;
