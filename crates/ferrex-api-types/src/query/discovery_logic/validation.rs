//! Typed validation diagnostics. Model feedback is bounded and separate from
//! public failure codes/counts; source errors retain the existing query contract.
#[cfg(test)]
mod tests;
use super::*;
use crate::api::types::semantic_discovery::{
    DiscoveryFailureDetails, DiscoveryFailureReason, DiscoverySemanticCriterion,
};

const DIAGNOSTIC_IDS: usize = 16;
const DIAGNOSTIC_ID_CHARS: usize = 64;

#[derive(Debug, Clone, Default)]
pub struct DiscoveryLogicValidationDiagnostics {
    pub missing_mapping_filter_ids: Vec<String>,
    pub missing_mapping_criterion_ids: Vec<String>,
    pub unused_filter_ids: Vec<String>,
    pub unused_criterion_ids: Vec<String>,
    pub unknown_filter_ids: Vec<String>,
    pub unknown_criterion_ids: Vec<String>,
    pub unbound_filter_ids: Vec<String>,
    pub missing_mapping_count: u16,
    pub unused_predicate_count: u16,
    pub unknown_predicate_count: u16,
    pub unbound_filter_count: u16,
}
impl DiscoveryLogicValidationDiagnostics {
    /// Public diagnostics contain counts only; no model-authored identity or text.
    pub fn safe_counts(&self) -> DiscoveryFailureDetails {
        DiscoveryFailureDetails {
            missing_clause_mappings: (self.missing_mapping_count > 0)
                .then_some(self.missing_mapping_count),
            unused_predicates: (self.unused_predicate_count > 0)
                .then_some(self.unused_predicate_count),
            unknown_predicates: (self.unknown_predicate_count > 0)
                .then_some(self.unknown_predicate_count),
            unbound_filters: (self.unbound_filter_count > 0)
                .then_some(self.unbound_filter_count),
            ..Default::default()
        }
    }
    /// Private model feedback only. Rebound at serialization even when a caller
    /// manually populated these public fields. This is never a public error body.
    pub fn model_feedback(&self) -> serde_json::Value {
        serde_json::json!({
            "missing_mapping_filter_ids": bounded_ids(self.missing_mapping_filter_ids.iter().map(String::as_str)),
            "missing_mapping_criterion_ids": bounded_ids(self.missing_mapping_criterion_ids.iter().map(String::as_str)),
            "unused_filter_ids": bounded_ids(self.unused_filter_ids.iter().map(String::as_str)),
            "unused_criterion_ids": bounded_ids(self.unused_criterion_ids.iter().map(String::as_str)),
            "unknown_filter_ids": bounded_ids(self.unknown_filter_ids.iter().map(String::as_str)),
            "unknown_criterion_ids": bounded_ids(self.unknown_criterion_ids.iter().map(String::as_str)),
            "unbound_filter_ids": bounded_ids(self.unbound_filter_ids.iter().map(String::as_str)),
            "missing_mapping_count": self.missing_mapping_count,
            "unused_predicate_count": self.unused_predicate_count,
            "unknown_predicate_count": self.unknown_predicate_count,
            "unbound_filter_count": self.unbound_filter_count
        })
    }
}

#[derive(Debug)]
pub struct DiscoveryLogicValidationError {
    pub reason: DiscoveryFailureReason,
    pub diagnostics: DiscoveryLogicValidationDiagnostics,
    pub source: QueryValidationError,
}
impl std::fmt::Display for DiscoveryLogicValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.source, f)
    }
}
impl std::error::Error for DiscoveryLogicValidationError {}

fn bounded_ids<'a>(ids: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    ids.into_iter()
        .take(DIAGNOSTIC_IDS)
        .map(|id| id.chars().take(DIAGNOSTIC_ID_CHARS).collect())
        .collect()
}
fn count(value: usize) -> u16 {
    u16::try_from(value).unwrap_or(u16::MAX)
}
fn failure(
    reason: DiscoveryFailureReason,
    source: impl Into<String>,
) -> DiscoveryLogicValidationError {
    DiscoveryLogicValidationError {
        reason,
        diagnostics: Default::default(),
        source: QueryValidationError(source.into()),
    }
}
fn unknown(
    id: &str,
    filter: bool,
    source: &str,
) -> DiscoveryLogicValidationError {
    let mut error = failure(DiscoveryFailureReason::UnknownPredicates, source);
    if filter {
        error.diagnostics.unknown_filter_ids = bounded_ids([id]);
    } else {
        error.diagnostics.unknown_criterion_ids = bounded_ids([id]);
    }
    error.diagnostics.unknown_predicate_count = 1;
    error
}

impl DiscoveryPlanLogic {
    pub fn validate_expression_bindings_detailed(
        &self,
        accepted: &[QueryExpression],
    ) -> Result<(), DiscoveryLogicValidationError> {
        let unbound: Vec<_> = self
            .deterministic_filters
            .iter()
            .filter(|filter| !accepted.contains(&filter.expression))
            .collect();
        if let Some(first) = unbound.first() {
            let mut error = failure(
                DiscoveryFailureReason::UnboundExpression,
                format!(
                    "Unbound deterministic filter {:?}: copy the complete expression returned by compile_query or expression_preview unchanged; preview a new expression before finalizing",
                    first.id
                ),
            );
            error.diagnostics.unbound_filter_count = count(unbound.len());
            error.diagnostics.unbound_filter_ids =
                bounded_ids(unbound.iter().map(|filter| filter.id.as_str()));
            return Err(error);
        }
        Ok(())
    }

    pub fn validate_detailed(
        &self,
        criteria: &[DiscoverySemanticCriterion],
    ) -> Result<(), DiscoveryLogicValidationError> {
        let structure =
            |text| failure(DiscoveryFailureReason::PlanStructure, text);
        if self
            .result_limit
            .is_some_and(|limit| !(1..=100_000).contains(&limit))
        {
            return Err(structure("Explicit result limit must be 1 to 100000"));
        }
        if self.deterministic_filters.len() > 128
            || self.clause_mappings.len() > 128
        {
            return Err(structure("Plan has too many filters or mappings"));
        }
        let mut filters = BTreeSet::new();
        for filter in &self.deterministic_filters {
            if filter.id.is_empty()
                || filter.id.len() > 64
                || !filters.insert(filter.id.as_str())
            {
                return Err(structure(
                    "Filter identities must be distinct and bounded",
                ));
            }
            filter.expression.validate().map_err(|source| {
                DiscoveryLogicValidationError {
                    reason: DiscoveryFailureReason::ToolExpression,
                    diagnostics: Default::default(),
                    source,
                }
            })?;
        }
        let criteria: BTreeSet<_> = criteria
            .iter()
            .map(|criterion| criterion.id.as_str())
            .collect();
        let mut used_filters = BTreeSet::new();
        let mut used_criteria = BTreeSet::new();
        self.expression.validate_at_detailed(
            0,
            &mut 0,
            &filters,
            &criteria,
            &mut used_filters,
            &mut used_criteria,
        )?;
        if filters != used_filters || criteria != used_criteria {
            let mut error = failure(
                DiscoveryFailureReason::UnusedPredicates,
                "Every filter and criterion must appear in complete plan logic",
            );
            error.diagnostics.unused_predicate_count = count(
                filters.difference(&used_filters).count()
                    + criteria.difference(&used_criteria).count(),
            );
            error.diagnostics.unused_filter_ids =
                bounded_ids(filters.difference(&used_filters).copied());
            error.diagnostics.unused_criterion_ids =
                bounded_ids(criteria.difference(&used_criteria).copied());
            return Err(error);
        }
        let mut mapped_filters = BTreeSet::new();
        let mut mapped_criteria = BTreeSet::new();
        for mapping in &self.clause_mappings {
            if mapping.clause.trim().is_empty()
                || mapping.clause.len() > 2048
                || (mapping.filter_ids.is_empty()
                    && mapping.criterion_ids.is_empty())
            {
                return Err(failure(
                    DiscoveryFailureReason::ClauseMappings,
                    "Every clause mapping requires text and a predicate",
                ));
            }
            for id in &mapping.filter_ids {
                if !filters.contains(id.as_str()) {
                    return Err(unknown(
                        id,
                        true,
                        "Clause references unknown filter",
                    ));
                }
                mapped_filters.insert(id.as_str());
            }
            for id in &mapping.criterion_ids {
                if !criteria.contains(id.as_str()) {
                    return Err(unknown(
                        id,
                        false,
                        "Clause references unknown criterion",
                    ));
                }
                mapped_criteria.insert(id.as_str());
            }
        }
        if mapped_filters != filters || mapped_criteria != criteria {
            let mut error = failure(
                DiscoveryFailureReason::ClauseMappings,
                "Every predicate requires a clause mapping",
            );
            error.diagnostics.missing_mapping_count = count(
                filters.difference(&mapped_filters).count()
                    + criteria.difference(&mapped_criteria).count(),
            );
            error.diagnostics.missing_mapping_filter_ids =
                bounded_ids(filters.difference(&mapped_filters).copied());
            error.diagnostics.missing_mapping_criterion_ids =
                bounded_ids(criteria.difference(&mapped_criteria).copied());
            return Err(error);
        }
        let expected = if criteria.is_empty() {
            DiscoveryClassificationDisposition::Deterministic
        } else if filters.is_empty() {
            DiscoveryClassificationDisposition::Semantic
        } else {
            DiscoveryClassificationDisposition::Mixed
        };
        if self.classification_disposition != expected {
            return Err(structure(
                "Classification disposition disagrees with plan predicates",
            ));
        }
        Ok(())
    }

    /// Source-level categories only; the established finite scope guards remain
    /// unchanged and still apply only to fresh plans, never stored Continue.
    pub fn validate_credit_scope_branches_detailed(
        &self,
        kinds: &[crate::api::types::intelligence::IntelligenceMediaKind],
    ) -> Result<(), DiscoveryLogicValidationError> {
        self.validate_credit_scope_branches(kinds)
            .map_err(|source| DiscoveryLogicValidationError {
                reason: DiscoveryFailureReason::CreditScope,
                diagnostics: Default::default(),
                source,
            })
    }
    pub fn validate_explicit_media_kind_clauses_detailed(
        &self,
        prompt: &str,
        kinds: &[crate::api::types::intelligence::IntelligenceMediaKind],
    ) -> Result<(), DiscoveryLogicValidationError> {
        self.validate_explicit_media_kind_clauses(prompt, kinds)
            .map_err(|source| DiscoveryLogicValidationError {
                reason: DiscoveryFailureReason::MediaKindScope,
                diagnostics: Default::default(),
                source,
            })
    }
}
impl DiscoveryPlanExpression {
    fn validate_at_detailed<'a>(
        &'a self,
        depth: usize,
        nodes: &mut usize,
        filters: &BTreeSet<&'a str>,
        criteria: &BTreeSet<&'a str>,
        used_filters: &mut BTreeSet<&'a str>,
        used_criteria: &mut BTreeSet<&'a str>,
    ) -> Result<(), DiscoveryLogicValidationError> {
        *nodes += 1;
        if depth > 16 || *nodes > 256 {
            return Err(failure(
                DiscoveryFailureReason::PlanStructure,
                "Plan logic exceeds complexity bounds",
            ));
        }
        match self {
            Self::All { expressions } | Self::Any { expressions } => {
                if expressions.is_empty() || expressions.len() > 64 {
                    return Err(failure(
                        DiscoveryFailureReason::PlanStructure,
                        "Empty or oversized Boolean plan group",
                    ));
                }
                for expression in expressions {
                    expression.validate_at_detailed(
                        depth + 1,
                        nodes,
                        filters,
                        criteria,
                        used_filters,
                        used_criteria,
                    )?;
                }
            }
            Self::Not { expression } => expression.validate_at_detailed(
                depth + 1,
                nodes,
                filters,
                criteria,
                used_filters,
                used_criteria,
            )?,
            Self::Filter { id } => {
                if !filters.contains(id.as_str()) {
                    return Err(unknown(
                        id,
                        true,
                        "Logic references unknown filter",
                    ));
                }
                used_filters.insert(id);
            }
            Self::Criterion { id } => {
                if !criteria.contains(id.as_str()) {
                    return Err(unknown(
                        id,
                        false,
                        "Logic references unknown criterion",
                    ));
                }
                used_criteria.insert(id);
            }
        }
        Ok(())
    }
}
