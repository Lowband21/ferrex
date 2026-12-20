//! Shared, bounded query language. Values are evaluated with Kleene three-valued
//! logic; missing metadata never becomes a match through negation.
mod entities;
mod library;
pub use entities::{
    QueryEntityKind, QueryEntityLookup, QueryEntityMatch,
    entity_lookup_tool_schema,
};
mod parser;
pub use library::{filter_indices_query, library_expression};
mod schema;
mod snapshot;
use chrono::NaiveDate;
pub use parser::{compile_builder, compile_named_builder};
pub use schema::{
    compile_builder_tool_schema, expression_json_schema, field_catalog,
};
use serde::{Deserialize, Serialize};
pub use snapshot::{append_episode_credits, metadata_from_snapshot};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TruthValue {
    True,
    False,
    Unknown,
}
impl TruthValue {
    pub fn negate(self) -> Self {
        match self {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Unknown => Self::Unknown,
        }
    }
    pub fn all(values: impl IntoIterator<Item = Self>) -> Self {
        let mut result = Self::True;
        for v in values {
            if v == Self::False {
                return Self::False;
            }
            if v == Self::Unknown {
                result = v;
            }
        }
        result
    }
    pub fn any(values: impl IntoIterator<Item = Self>) -> Self {
        let mut result = Self::False;
        for v in values {
            if v == Self::True {
                return Self::True;
            }
            if v == Self::Unknown {
                result = v;
            }
        }
        result
    }
}
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum QueryField {
    MediaKind,
    Title,
    Description,
    ReleaseDate,
    ReleaseYear,
    FirstAirDate,
    LastAirDate,
    ProductionCompanyId,
    Genre,
    KeywordId,
    Keyword,
    CollectionId,
    RuntimeMinutes,
    OriginalLanguage,
    SpokenLanguage,
    ProductionCountry,
    OriginCountry,
    Rating,
    Certification,
    SeriesStatus,
    NetworkId,
    InProduction,
    Resolution,
    WatchStatus,
    Cast,
    Crew,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum QueryValue {
    Text(String),
    Integer(i64),
    Number(f64),
    Date(String),
    Boolean(bool),
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum QueryExpression {
    All { expressions: Vec<Self> },
    Any { expressions: Vec<Self> },
    Not { expression: Box<Self> },
    Predicate { predicate: QueryPredicate },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum QueryPredicate {
    Equal {
        field: QueryField,
        value: QueryValue,
    },
    In {
        field: QueryField,
        values: Vec<QueryValue>,
    },
    Between {
        field: QueryField,
        min: QueryValue,
        max: QueryValue,
    },
    Contains {
        field: QueryField,
        text: String,
    },
    Credit {
        credit: CreditPredicate,
    },
    /// Inclusive original-run overlap, not premiere-year matching.
    SeriesRunOverlaps {
        start: String,
        end: String,
    },
}
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum CreditKind {
    Cast,
    Crew,
}
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum CreditScope {
    Movie,
    SeriesAggregate,
    Episode,
    GuestStar,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreditPredicate {
    /// Resolved TMDB identity; names must first pass entity lookup.
    pub person_id: i64,
    pub kind: CreditKind,
    #[serde(default)]
    pub job: Option<String>,
    #[serde(default)]
    pub department: Option<String>,
    /// Empty means any verified scope, including episode guest appearances.
    #[serde(default)]
    pub scopes: Vec<CreditScope>,
}
impl CreditPredicate {
    fn applicable_scopes(&self, metadata: &QueryMetadata) -> Vec<CreditScope> {
        let known_kind = metadata
            .fields
            .get(&QueryField::MediaKind)
            .filter(|field| field.complete)
            .and_then(|field| match field.values.as_slice() {
                [QueryValue::Text(kind)] => Some(normalized(kind)),
                _ => None,
            });
        let compatible = match known_kind.as_deref() {
            Some("movie") => Some(vec![CreditScope::Movie]),
            Some("series") => {
                let mut scopes =
                    vec![CreditScope::SeriesAggregate, CreditScope::Episode];
                if self.kind == CreditKind::Cast {
                    scopes.push(CreditScope::GuestStar);
                }
                Some(scopes)
            }
            Some("episode") => {
                let mut scopes = vec![CreditScope::Episode];
                if self.kind == CreditKind::Cast {
                    scopes.push(CreditScope::GuestStar);
                }
                Some(scopes)
            }
            _ => None,
        };
        match compatible {
            Some(scopes) if self.scopes.is_empty() => scopes,
            Some(scopes) => self
                .scopes
                .iter()
                .copied()
                .filter(|scope| scopes.contains(scope))
                .collect(),
            None if !self.scopes.is_empty() => self.scopes.clone(),
            None => {
                // An unknown kind cannot prove that movie or series scopes
                // are inapplicable. Positive verified credits remain useful.
                let mut scopes = vec![
                    CreditScope::Movie,
                    CreditScope::SeriesAggregate,
                    CreditScope::Episode,
                ];
                if self.kind == CreditKind::Cast {
                    scopes.push(CreditScope::GuestStar);
                }
                scopes
            }
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryCredit {
    pub person_id: i64,
    pub name: String,
    #[serde(default)]
    pub order: Option<u32>,
    #[serde(default)]
    pub episode_count: Option<u32>,
    #[serde(default)]
    pub total_episode_count: Option<u32>,
    pub kind: CreditKind,
    pub job: Option<String>,
    pub department: Option<String>,
    pub character: Option<String>,
    pub scope: CreditScope,
    pub credit_id: Option<String>,
    pub episode_id: Option<uuid::Uuid>,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct KnownValues {
    pub values: Vec<QueryValue>,
    /// Only true after successfully fetching the whole field. Empty incomplete
    /// lists and absent scalar values are unknown, not evidence of absence.
    pub complete: bool,
}
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
pub struct CreditCoverage {
    pub kind: CreditKind,
    pub scope: CreditScope,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QueryMetadata {
    pub fields: BTreeMap<QueryField, KnownValues>,
    pub credits: Vec<QueryCredit>,
    pub complete_credit_scopes: BTreeSet<CreditCoverage>,
}
impl QueryMetadata {
    pub fn known(&mut self, field: QueryField, values: Vec<QueryValue>) {
        self.fields.insert(
            field,
            KnownValues {
                values,
                complete: true,
            },
        );
    }
    pub fn observed(&mut self, field: QueryField, values: Vec<QueryValue>) {
        self.fields.insert(
            field,
            KnownValues {
                values,
                complete: false,
            },
        );
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryEvaluation {
    pub truth: TruthValue,
    pub matched_facts: Vec<String>,
    pub missing_fields: BTreeSet<QueryField>,
}
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct QueryValidationError(pub String);
fn invalid(text: &str) -> QueryValidationError {
    QueryValidationError(text.into())
}
fn normalized(s: &str) -> String {
    s.trim().to_lowercase()
}
fn date(s: &str) -> bool {
    NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .is_ok_and(|d| d.format("%Y-%m-%d").to_string() == s)
}
impl QueryField {
    fn accepts(self, v: &QueryValue) -> bool {
        use QueryField::*;
        match self {
            ReleaseDate | FirstAirDate | LastAirDate => {
                matches!(v,QueryValue::Date(d) if date(d))
            }
            ProductionCompanyId | KeywordId | CollectionId | NetworkId => {
                matches!(v,QueryValue::Integer(n) if *n>0)
            }
            ReleaseYear | RuntimeMinutes | Resolution => {
                matches!(v,QueryValue::Integer(n) if *n>=0)
            }
            Rating => {
                matches!(v,QueryValue::Number(n) if n.is_finite() && (0.0..=10.0).contains(n))
                    || matches!(v,QueryValue::Integer(n) if (0..=10).contains(n))
            }
            InProduction => matches!(v, QueryValue::Boolean(_)),
            MediaKind => {
                matches!(v,QueryValue::Text(s) if matches!(s.as_str(),"movie"|"series"|"episode"))
            }
            WatchStatus => {
                matches!(v,QueryValue::Text(s) if matches!(s.as_str(),"unwatched"|"in_progress"|"completed"))
            }
            Cast | Crew => false,
            _ => {
                matches!(v,QueryValue::Text(s) if !s.trim().is_empty() && s.len()<=1024)
            }
        }
    }
    fn ordered(self) -> bool {
        matches!(
            self,
            Self::ReleaseDate
                | Self::FirstAirDate
                | Self::LastAirDate
                | Self::ReleaseYear
                | Self::RuntimeMinutes
                | Self::Resolution
                | Self::Rating
        )
    }
    pub fn from_name(name: &str) -> Result<Self, QueryValidationError> {
        serde_json::from_value(serde_json::Value::String(name.into()))
            .map_err(|_| invalid("Unknown query field"))
    }
}
pub fn compare_query_values(
    a: &QueryValue,
    b: &QueryValue,
) -> Option<std::cmp::Ordering> {
    match (a, b) {
        (QueryValue::Text(a), QueryValue::Text(b)) => {
            Some(normalized(a).cmp(&normalized(b)))
        }
        (QueryValue::Date(a), QueryValue::Date(b)) => Some(a.cmp(b)),
        (QueryValue::Integer(a), QueryValue::Integer(b)) => Some(a.cmp(b)),
        (QueryValue::Number(a), QueryValue::Number(b)) => a.partial_cmp(b),
        (QueryValue::Integer(a), QueryValue::Number(b)) => {
            (*a as f64).partial_cmp(b)
        }
        (QueryValue::Number(a), QueryValue::Integer(b)) => {
            a.partial_cmp(&(*b as f64))
        }
        (QueryValue::Boolean(a), QueryValue::Boolean(b)) => Some(a.cmp(b)),
        _ => None,
    }
}
impl QueryExpression {
    pub fn description(&self) -> String {
        match self {
            Self::Predicate { predicate } => predicate.description(),
            Self::Not { expression } => {
                format!("not ({})", expression.description())
            }
            Self::All { expressions } => expressions
                .iter()
                .map(Self::description)
                .collect::<Vec<_>>()
                .join(" and "),
            Self::Any { expressions } => expressions
                .iter()
                .map(Self::description)
                .collect::<Vec<_>>()
                .join(" or "),
        }
    }
    pub fn validate(&self) -> Result<(), QueryValidationError> {
        let mut count = 0;
        self.validate_at(0, &mut count)
    }
    fn validate_at(
        &self,
        depth: usize,
        count: &mut usize,
    ) -> Result<(), QueryValidationError> {
        *count += 1;
        if depth > 16 || *count > 256 {
            return Err(invalid("Query exceeds 16 levels or 256 nodes"));
        }
        match self {
            Self::All { expressions } | Self::Any { expressions } => {
                if expressions.is_empty() || expressions.len() > 64 {
                    return Err(invalid(
                        "Boolean group requires 1 to 64 expressions",
                    ));
                }
                for e in expressions {
                    e.validate_at(depth + 1, count)?;
                }
            }
            Self::Not { expression } => {
                expression.validate_at(depth + 1, count)?
            }
            Self::Predicate { predicate } => predicate.validate()?,
        }
        Ok(())
    }
    pub fn evaluate(&self, metadata: &QueryMetadata) -> QueryEvaluation {
        match self {
            Self::Predicate { predicate } => predicate.evaluate(metadata),
            Self::Not { expression } => {
                let mut e = expression.evaluate(metadata);
                e.truth = e.truth.negate();
                e.matched_facts.clear();
                if e.truth == TruthValue::True {
                    e.matched_facts.push(format!(
                        "Verified exclusion: {}",
                        expression.description()
                    ));
                }
                e
            }
            Self::All { expressions } | Self::Any { expressions } => {
                let results: Vec<_> =
                    expressions.iter().map(|e| e.evaluate(metadata)).collect();
                let truth = if matches!(self, Self::All { .. }) {
                    TruthValue::all(results.iter().map(|e| e.truth))
                } else {
                    TruthValue::any(results.iter().map(|e| e.truth))
                };
                let mut out = QueryEvaluation {
                    truth,
                    matched_facts: vec![],
                    missing_fields: BTreeSet::new(),
                };
                for r in results {
                    if r.truth == TruthValue::True {
                        out.matched_facts.extend(r.matched_facts);
                    }
                    if truth == TruthValue::Unknown {
                        out.missing_fields.extend(r.missing_fields);
                    }
                }
                out
            }
        }
    }
}
impl QueryPredicate {
    fn description(&self) -> String {
        let label = |field: &QueryField| {
            serde_json::to_value(field)
                .ok()
                .and_then(|v| v.as_str().map(|s| s.replace('_', " ")))
                .unwrap_or_default()
        };
        let value = |value: &QueryValue| match value {
            QueryValue::Text(s) | QueryValue::Date(s) => s.clone(),
            QueryValue::Integer(v) => v.to_string(),
            QueryValue::Number(v) => v.to_string(),
            QueryValue::Boolean(v) => v.to_string(),
        };
        match self {
            Self::Equal { field, value: v } => {
                format!("{}: {}", label(field), value(v))
            }
            Self::In { field, values } => format!(
                "{} matches {}",
                label(field),
                values.iter().map(value).collect::<Vec<_>>().join(" or ")
            ),
            Self::Between { field, min, max } => format!(
                "{} between {} and {}",
                label(field),
                value(min),
                value(max)
            ),
            Self::Contains { field, text } => {
                format!("{} contains {text:?}", label(field))
            }
            Self::Credit { credit } => format!(
                "{} credit for TMDB person {}{}{}",
                if credit.kind == CreditKind::Cast {
                    "cast"
                } else {
                    "crew"
                },
                credit.person_id,
                credit
                    .job
                    .as_ref()
                    .map(|job| format!(", job {job}"))
                    .unwrap_or_default(),
                credit
                    .department
                    .as_ref()
                    .map(|department| format!(", department {department}"))
                    .unwrap_or_default()
            ),
            Self::SeriesRunOverlaps { start, end } => {
                format!("original series run overlaps {start} to {end}")
            }
        }
    }
    fn validate(&self) -> Result<(), QueryValidationError> {
        match self {
            Self::Equal { field, value } => {
                if !field.accepts(value) {
                    return Err(invalid("Value does not match field type"));
                }
            }
            Self::In { field, values } => {
                if values.is_empty()
                    || values.len() > 128
                    || values.iter().any(|v| !field.accepts(v))
                {
                    return Err(invalid(
                        "Membership requires 1 to 128 typed values",
                    ));
                }
            }
            Self::Between { field, min, max } => {
                if !field.ordered()
                    || !field.accepts(min)
                    || !field.accepts(max)
                    || compare_query_values(min, max).is_none_or(|c| c.is_gt())
                {
                    return Err(invalid("Invalid typed range"));
                }
            }
            Self::Contains { field, text } => {
                if !matches!(
                    field,
                    QueryField::Title
                        | QueryField::Description
                        | QueryField::Keyword
                ) || text.trim().is_empty()
                    || text.len() > 512
                {
                    return Err(invalid(
                        "Text search requires title, description or keyword",
                    ));
                }
            }
            Self::Credit { credit } => {
                if credit.person_id <= 0
                    || credit.scopes.len() > 4
                    || credit
                        .job
                        .as_ref()
                        .is_some_and(|s| s.trim().is_empty() || s.len() > 128)
                    || credit
                        .department
                        .as_ref()
                        .is_some_and(|s| s.trim().is_empty() || s.len() > 128)
                    || (credit.kind == CreditKind::Cast
                        && (credit.job.is_some()
                            || credit.department.is_some()))
                {
                    return Err(invalid(
                        "Invalid same-credit identity or role",
                    ));
                }
            }
            Self::SeriesRunOverlaps { start, end } => {
                if !date(start) || !date(end) || start > end {
                    return Err(invalid("Invalid original-run date range"));
                }
            }
        }
        Ok(())
    }
    fn evaluate(&self, m: &QueryMetadata) -> QueryEvaluation {
        let mut missing_fields = BTreeSet::new();
        let mut facts = vec![];
        let truth = match self {
            Self::Credit { credit: p } => {
                // A scope union means any compatible scope. Requiring a
                // movie's absent series coverage would turn a complete credit
                // non-match into Unknown. Only a complete, recognized media
                // kind may eliminate incompatible scopes (possibly all).
                let expected = p.applicable_scopes(m);
                let found = m.credits.iter().find(|c| {
                    c.person_id == p.person_id
                        && c.kind == p.kind
                        && expected.contains(&c.scope)
                        && p.job.as_ref().is_none_or(|job| {
                            c.job.as_ref().is_some_and(|v| {
                                normalized(v) == normalized(job)
                            })
                        })
                        && p.department.as_ref().is_none_or(|dep| {
                            c.department.as_ref().is_some_and(|v| {
                                normalized(v) == normalized(dep)
                            })
                        })
                });
                if let Some(c) = found {
                    facts.push(format!(
                        "{} (TMDB {}): {} [{}{}]",
                        c.name,
                        c.person_id,
                        c.job.as_deref().unwrap_or("cast"),
                        serde_json::to_string(&c.scope).unwrap_or_default(),
                        c.episode_id
                            .map(|id| format!(", episode {id}"))
                            .unwrap_or_default()
                    ));
                    TruthValue::True
                } else {
                    if expected.iter().all(|scope| {
                        m.complete_credit_scopes.contains(&CreditCoverage {
                            kind: p.kind,
                            scope: *scope,
                        })
                    }) {
                        TruthValue::False
                    } else {
                        missing_fields.insert(if p.kind == CreditKind::Cast {
                            QueryField::Cast
                        } else {
                            QueryField::Crew
                        });
                        TruthValue::Unknown
                    }
                }
            }
            Self::SeriesRunOverlaps { start, end } => {
                let first = m
                    .fields
                    .get(&QueryField::FirstAirDate)
                    .and_then(|v| v.values.first());
                let last = m
                    .fields
                    .get(&QueryField::LastAirDate)
                    .and_then(|v| v.values.first());
                let ongoing = m
                    .fields
                    .get(&QueryField::InProduction)
                    .and_then(|v| v.values.first())
                    == Some(&QueryValue::Boolean(true));
                match first {
                    Some(QueryValue::Date(first)) if first > end => {
                        if m.fields
                            .get(&QueryField::FirstAirDate)
                            .is_some_and(|v| v.complete)
                        {
                            TruthValue::False
                        } else {
                            missing_fields.insert(QueryField::FirstAirDate);
                            TruthValue::Unknown
                        }
                    }
                    Some(QueryValue::Date(first)) if first >= start => {
                        TruthValue::True
                    }
                    Some(QueryValue::Date(_))
                        if ongoing
                            && start
                                <= &chrono::Utc::now()
                                    .format("%Y-%m-%d")
                                    .to_string() =>
                    {
                        TruthValue::True
                    }
                    Some(QueryValue::Date(_)) => match last {
                        Some(QueryValue::Date(last)) => {
                            if last >= start {
                                TruthValue::True
                            } else if m
                                .fields
                                .get(&QueryField::LastAirDate)
                                .is_some_and(|v| v.complete)
                            {
                                TruthValue::False
                            } else {
                                missing_fields.insert(QueryField::LastAirDate);
                                TruthValue::Unknown
                            }
                        }
                        _ => {
                            missing_fields.insert(QueryField::LastAirDate);
                            TruthValue::Unknown
                        }
                    },
                    _ => {
                        missing_fields.insert(QueryField::FirstAirDate);
                        TruthValue::Unknown
                    }
                }
            }
            _ => {
                let field = match self {
                    Self::Equal { field, .. }
                    | Self::In { field, .. }
                    | Self::Between { field, .. }
                    | Self::Contains { field, .. } => *field,
                    _ => unreachable!(),
                };
                let value = m.fields.get(&field);
                let matched=value.is_some_and(|set|set.values.iter().any(|v|match self {
                    Self::Equal{value,..}=>compare_query_values(v,value).is_some_and(|c|c.is_eq()),
                    Self::In{values,..}=>values.iter().any(|value|compare_query_values(v,value).is_some_and(|c|c.is_eq())),
                    Self::Between{min,max,..}=>compare_query_values(v,min).is_some_and(|c|!c.is_lt())&&compare_query_values(v,max).is_some_and(|c|!c.is_gt()),
                    Self::Contains{text,..}=>matches!(v,QueryValue::Text(s) if normalized(s).contains(&normalized(text))),_=>false}));
                if matched {
                    TruthValue::True
                } else if value.is_some_and(|v| v.complete) {
                    TruthValue::False
                } else {
                    missing_fields.insert(field);
                    TruthValue::Unknown
                }
            }
        };
        if truth == TruthValue::True && facts.is_empty() {
            facts.push(self.description());
        }
        QueryEvaluation {
            truth,
            matched_facts: facts,
            missing_fields,
        }
    }
}
/// Movies use release dates; series use their original run unless premiere was
/// explicitly requested. Keeps disjoint eras as separate branches.
pub fn era_expression(start: i32, end: i32) -> QueryExpression {
    let pred = |p| QueryExpression::Predicate { predicate: p };
    let kind = |k: &str| {
        pred(QueryPredicate::Equal {
            field: QueryField::MediaKind,
            value: QueryValue::Text(k.into()),
        })
    };
    let start = format!("{start:04}-01-01");
    let end = format!("{end:04}-12-31");
    QueryExpression::Any {
        expressions: vec![
            QueryExpression::All {
                expressions: vec![
                    kind("movie"),
                    pred(QueryPredicate::Between {
                        field: QueryField::ReleaseDate,
                        min: QueryValue::Date(start.clone()),
                        max: QueryValue::Date(end.clone()),
                    }),
                ],
            },
            QueryExpression::All {
                expressions: vec![
                    kind("series"),
                    pred(QueryPredicate::SeriesRunOverlaps { start, end }),
                ],
            },
        ],
    }
}
#[cfg(test)]
mod tests;
