//! Fresh planner safeguard, separate from shared query validity and evaluation.
use super::{DiscoveryPlanExpression, DiscoveryPlanLogic};
use crate::{
    api::types::intelligence::IntelligenceMediaKind,
    query::expression::{
        CreditKind, CreditScope, QueryExpression, QueryField, QueryPredicate,
        QueryValidationError, QueryValue,
    },
};
use std::collections::BTreeMap;

type Kinds = u8;
const MOVIE: Kinds = 1;
const SERIES: Kinds = 2;
const SEASON: Kinds = 4;
const EPISODE: Kinds = 8;
// Unrecognized kinds never prove a narrowing, including through NOT.
const OTHER: Kinds = 16;
const ALL: Kinds = MOVIE | SERIES | SEASON | EPISODE | OTHER;

#[derive(Clone, Copy)]
struct Possible {
    yes: Kinds,
    no: Kinds,
}
impl Possible {
    const UNKNOWN: Self = Self { yes: ALL, no: ALL };

    fn for_outcome(self, negated: bool) -> Kinds {
        if negated { self.no } else { self.yes }
    }
}

struct Node<'a> {
    possible: Possible,
    kind: NodeKind<'a>,
}
enum NodeKind<'a> {
    All(Vec<Node<'a>>),
    Any(Vec<Node<'a>>),
    Not(Box<Node<'a>>),
    Leaf,
    Filter { id: &'a str, child: Box<Node<'a>> },
    Criterion { id: &'a str },
    NarrowCast { filter: &'a str, kinds: Kinds },
}

pub(super) struct KindRequirement<'a> {
    pub kind: IntelligenceMediaKind,
    pub clause: &'a str,
}

impl DiscoveryPlanLogic {
    /// Require explicit media-kind gates for coarse, narrowed cast scopes in a
    /// fresh plan. Call after ordinary plan validation, only during planning;
    /// manual queries and persisted Continue plans keep their existing meaning.
    ///
    /// Empty scopes are the default unqualified actor query. Explicit episode
    /// and guest scopes remain legitimate role restrictions. Movie and series
    /// aggregate scopes alone require a kind gate in the same Boolean branch,
    /// or an immutable global kind control. This never infers intent from prose
    /// or rewrites a predicate. A gate proves structure, not user intent.
    pub fn validate_credit_scope_branches(
        &self,
        immutable_media_kinds: &[IntelligenceMediaKind],
    ) -> Result<(), QueryValidationError> {
        if self.deterministic_filters.len() > 128 {
            return Err(QueryValidationError("Too many scope filters".into()));
        }
        let mut filters = BTreeMap::new();
        for filter in &self.deterministic_filters {
            filter.expression.validate()?;
            if filters
                .insert(filter.id.as_str(), &filter.expression)
                .is_some()
            {
                return Err(QueryValidationError(
                    "Duplicate scope filter".into(),
                ));
            }
        }
        let context = immutable_kind_context(immutable_media_kinds);
        let root = Node::plan(&self.expression, &filters, 0, &mut 0)?;
        root.check(context, false)
    }

    pub(super) fn validate_mapped_leaf_kinds(
        &self,
        immutable_media_kinds: &[IntelligenceMediaKind],
        filters_required: &BTreeMap<&str, KindRequirement<'_>>,
        criteria_required: &BTreeMap<&str, KindRequirement<'_>>,
    ) -> Result<(), QueryValidationError> {
        let mut filters = BTreeMap::new();
        for filter in &self.deterministic_filters {
            filter.expression.validate()?;
            if filters
                .insert(filter.id.as_str(), &filter.expression)
                .is_some()
            {
                return Err(QueryValidationError(
                    "Duplicate scope filter".into(),
                ));
            }
        }
        let root = Node::plan(&self.expression, &filters, 0, &mut 0)?;
        root.check_mapped(
            immutable_kind_context(immutable_media_kinds),
            false,
            filters_required,
            criteria_required,
        )
    }
}

fn kind_mask(kind: IntelligenceMediaKind) -> Kinds {
    match kind {
        IntelligenceMediaKind::Movie => MOVIE,
        IntelligenceMediaKind::Series => SERIES,
        IntelligenceMediaKind::Season => SEASON,
        IntelligenceMediaKind::Episode => EPISODE,
    }
}

fn immutable_kind_context(kinds: &[IntelligenceMediaKind]) -> Kinds {
    if kinds.is_empty() {
        ALL
    } else {
        kinds.iter().fold(0, |mask, kind| mask | kind_mask(*kind))
    }
}

impl<'a> Node<'a> {
    fn join(children: Vec<Self>, all: bool) -> Self {
        let possible = if all {
            Possible {
                yes: children.iter().fold(ALL, |v, c| v & c.possible.yes),
                no: children.iter().fold(0, |v, c| v | c.possible.no),
            }
        } else {
            Possible {
                yes: children.iter().fold(0, |v, c| v | c.possible.yes),
                no: children.iter().fold(ALL, |v, c| v & c.possible.no),
            }
        };
        Self {
            possible,
            kind: if all {
                NodeKind::All(children)
            } else {
                NodeKind::Any(children)
            },
        }
    }

    fn not(child: Self) -> Self {
        Self {
            possible: Possible {
                yes: child.possible.no,
                no: child.possible.yes,
            },
            kind: NodeKind::Not(Box::new(child)),
        }
    }

    fn plan(
        expression: &'a DiscoveryPlanExpression,
        filters: &BTreeMap<&'a str, &'a QueryExpression>,
        depth: usize,
        nodes: &mut usize,
    ) -> Result<Self, QueryValidationError> {
        *nodes += 1;
        if depth > 16 || *nodes > 256 {
            return Err(QueryValidationError(
                "Scope logic is too complex".into(),
            ));
        }
        Ok(match expression {
            DiscoveryPlanExpression::All { expressions }
            | DiscoveryPlanExpression::Any { expressions } => {
                if expressions.is_empty() || expressions.len() > 64 {
                    return Err(QueryValidationError(
                        "Scope branches must be bounded and nonempty".into(),
                    ));
                }
                Self::join(
                    expressions
                        .iter()
                        .map(|e| Self::plan(e, filters, depth + 1, nodes))
                        .collect::<Result<_, _>>()?,
                    matches!(expression, DiscoveryPlanExpression::All { .. }),
                )
            }
            DiscoveryPlanExpression::Not { expression } => {
                Self::not(Self::plan(expression, filters, depth + 1, nodes)?)
            }
            DiscoveryPlanExpression::Filter { id } => {
                let expression = filters.get(id.as_str()).ok_or_else(|| {
                    QueryValidationError(format!(
                        "Scope logic references unknown filter {id:?}"
                    ))
                })?;
                let child = Self::query(expression, id);
                Self {
                    possible: child.possible,
                    kind: NodeKind::Filter {
                        id,
                        child: Box::new(child),
                    },
                }
            }
            DiscoveryPlanExpression::Criterion { id } => Self {
                possible: Possible::UNKNOWN,
                kind: NodeKind::Criterion { id },
            },
        })
    }

    fn query(expression: &'a QueryExpression, filter: &'a str) -> Self {
        match expression {
            QueryExpression::All { expressions }
            | QueryExpression::Any { expressions } => Self::join(
                expressions.iter().map(|e| Self::query(e, filter)).collect(),
                matches!(expression, QueryExpression::All { .. }),
            ),
            QueryExpression::Not { expression } => {
                Self::not(Self::query(expression, filter))
            }
            QueryExpression::Predicate { predicate } => {
                let kind = match predicate {
                    QueryPredicate::Credit { credit }
                        if credit.kind == CreditKind::Cast
                            && !credit.scopes.is_empty()
                            && credit.scopes.iter().all(|s| {
                                matches!(
                                    s,
                                    CreditScope::Movie
                                        | CreditScope::SeriesAggregate
                                )
                            }) =>
                    {
                        let kinds =
                            credit.scopes.iter().fold(0, |mask, scope| {
                                mask | if *scope == CreditScope::Movie {
                                    MOVIE
                                } else {
                                    SERIES
                                }
                            });
                        NodeKind::NarrowCast { filter, kinds }
                    }
                    _ => NodeKind::Leaf,
                };
                Self {
                    possible: predicate_kinds(predicate),
                    kind,
                }
            }
        }
    }

    fn check(
        &self,
        context: Kinds,
        negated: bool,
    ) -> Result<(), QueryValidationError> {
        match &self.kind {
            NodeKind::All(children) | NodeKind::Any(children) => {
                // Analyze Boolean polarity without expanding to DNF. Sibling
                // constraints combine only in an effective conjunction.
                let conjunction =
                    matches!(self.kind, NodeKind::All(_)) != negated;
                let context = if conjunction {
                    context & self.possible.for_outcome(negated)
                } else {
                    context
                };
                for child in children {
                    child.check(context, negated)?;
                }
            }
            NodeKind::Not(child) => child.check(context, !negated)?,
            NodeKind::Filter { child, .. } => child.check(context, negated)?,
            NodeKind::NarrowCast { filter, kinds }
                if context == 0 || context & !*kinds != 0 =>
            {
                return Err(QueryValidationError(format!(
                    "Narrow cast scopes in filter {filter:?} need a matching explicit media_kind restriction in the same Boolean branch or immutable global controls. For an unqualified actor request, omit scopes (scopes=[]) to include all compatible movie, series, episode and verified guest credits. Keep a narrow cast scope only for a user-requested kind restriction, then preview the complete gated expression; do not invent a kind restriction to satisfy validation."
                )));
            }
            NodeKind::NarrowCast { .. }
            | NodeKind::Leaf
            | NodeKind::Criterion { .. } => {}
        }
        Ok(())
    }

    fn check_mapped(
        &self,
        context: Kinds,
        negated: bool,
        filters: &BTreeMap<&str, KindRequirement<'_>>,
        criteria: &BTreeMap<&str, KindRequirement<'_>>,
    ) -> Result<(), QueryValidationError> {
        match &self.kind {
            NodeKind::All(children) | NodeKind::Any(children) => {
                let conjunction =
                    matches!(self.kind, NodeKind::All(_)) != negated;
                let context = if conjunction {
                    context & self.possible.for_outcome(negated)
                } else {
                    context
                };
                for child in children {
                    child.check_mapped(context, negated, filters, criteria)?;
                }
            }
            NodeKind::Not(child) => {
                child.check_mapped(context, !negated, filters, criteria)?
            }
            NodeKind::Filter { id, .. } => {
                if let Some(required) = filters.get(id).filter(|_| !negated) {
                    check_required_kind(
                        required,
                        "filter",
                        id,
                        context & self.possible.for_outcome(negated),
                    )?;
                }
            }
            NodeKind::Criterion { id } => {
                if let Some(required) = criteria.get(id).filter(|_| !negated) {
                    check_required_kind(required, "criterion", id, context)?;
                }
            }
            NodeKind::Leaf | NodeKind::NarrowCast { .. } => {}
        }
        Ok(())
    }
}

fn check_required_kind(
    required: &KindRequirement<'_>,
    leaf: &str,
    id: &str,
    context: Kinds,
) -> Result<(), QueryValidationError> {
    if context == 0 || context & !kind_mask(required.kind) != 0 {
        let kind = match required.kind {
            IntelligenceMediaKind::Movie => "movie",
            IntelligenceMediaKind::Series => "series",
            IntelligenceMediaKind::Season => "season",
            IntelligenceMediaKind::Episode => "episode",
        };
        let clause: String = required.clause.chars().take(64).collect();
        let suffix = if clause.len() < required.clause.len() {
            "…"
        } else {
            ""
        };
        return Err(QueryValidationError(format!(
            "Explicit media-kind clause {clause:?}{suffix} requires media_kind={kind:?} for mapped {leaf} {id:?}; preview its complete branch-local kind gate or use immutable kind controls, without narrowing other OR branches."
        )));
    }
    Ok(())
}

fn value_kind(value: &QueryValue) -> Kinds {
    match value {
        QueryValue::Text(value) => match value.trim().to_lowercase().as_str() {
            "movie" => MOVIE,
            "series" => SERIES,
            "season" => SEASON,
            "episode" => EPISODE,
            _ => OTHER,
        },
        _ => OTHER,
    }
}

fn predicate_kinds(predicate: &QueryPredicate) -> Possible {
    let yes = match predicate {
        QueryPredicate::Equal {
            field: QueryField::MediaKind,
            value,
        } => value_kind(value),
        QueryPredicate::In {
            field: QueryField::MediaKind,
            values,
        } => values
            .iter()
            .fold(0, |mask, value| mask | value_kind(value)),
        // Other fields, credits, ranges and text fragments cannot prove an
        // explicit kind gate. Unknown metadata is never used as a restriction.
        _ => return Possible::UNKNOWN,
    };
    Possible {
        yes,
        no: (ALL & !yes) | OTHER,
    }
}

#[cfg(test)]
mod tests;
