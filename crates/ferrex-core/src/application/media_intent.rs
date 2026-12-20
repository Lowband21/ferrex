//! Media intent is independent of model transport, catalog access and the
//! destination of a selection. The model describes alternatives. The compiler
//! owns identities, predicate links, evidence recipes and immutable controls.
use crate::{
    api::types::{lab::HardFilters, semantic_discovery::*},
    query::{discovery_logic::*, expression::*},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) type Name = (QueryEntityKind, String);
pub(crate) type Resolution = BTreeMap<Name, i64>;
type PlanExpr = DiscoveryPlanExpression;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MediaIntent {
    /// Optional only on the first pass of a research-enabled run.
    pub unfamiliar_term: Option<String>,
    limit: usize,
    branches: Vec<Branch>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Branch {
    clause: String,
    sources: Vec<usize>,
    kind: Kind,
    catalog: Vec<Condition>,
    story: Vec<Criterion>,
    facts: Vec<Criterion>,
}

/// A filter can rule out a whole library, including titles with incomplete
/// metadata. Require the viewer's actual wording for each such decision.
#[derive(Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Condition {
    quote: String,
    expression: String,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Movie,
    Series,
    Either,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Criterion {
    setting_quote: String,
    question: String,
    focus_quote: String,
    avoid: Vec<String>,
    /// Recall hints only. The compiler never makes them selectable identities.
    examples: Vec<String>,
}

/// Keep explicit setting declarations separate from comparisons. Only
/// read a whole source for a single unambiguous, unrevised story request.
fn declared_setting(text: &str) -> Option<&str> {
    static DECLARED: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| {
            regex::Regex::new(r"(?i)^([\p{L}\d][\p{L}\d '&’\-]{0,72}?)\s+(?:is|was|as|serves as)\s+(?:(?:just|only|simply|merely)\s+)?(?:the|a|an)\s+(?:backdrop|setting|background)\b").unwrap()
        });
    DECLARED
        .captures(text.trim())
        .and_then(|c| c.get(1))
        .map(|m| m.as_str())
}

pub(crate) struct CompiledIntent {
    pub plan: DiscoveryQueryPlan,
    /// Indices in the original request and its ordered revisions, per clause.
    pub sources: Vec<Vec<usize>>,
}

pub(crate) fn schema() -> Value {
    let terms = json!({"type":"array","maxItems":8,"items":{"type":"string","minLength":1,"maxLength":160}});
    let criterion = json!({
        "type":"object","additionalProperties":false,"required":["setting_quote","focus_quote","question","avoid","examples"],
        "properties":{
            "setting_quote":{"type":"string","maxLength":96},
            "focus_quote":{"type":"string","minLength":1,"maxLength":160},
            "question":{"type":"string","minLength":1,"maxLength":248},
            "avoid":terms,
            "examples":terms
        }
    });
    let branch = json!({
        "type":"object","additionalProperties":false,"required":["sources","catalog","story","facts","clause","kind"],
        "properties":{
            "kind":{"type":"string","enum":["movie","series","either"]},
            "sources":{"type":"array","minItems":1,"maxItems":9,"items":{"type":"integer","minimum":0,"maximum":8}},
            "catalog":{"type":"array","maxItems":16,"items":{
                "type":"object","additionalProperties":false,"required":["quote","expression"],
                "properties":{"quote":{"type":"string","minLength":1,"maxLength":512},
                              "expression":{"type":"string","minLength":1,"maxLength":4096}}
            }},
            "story":{"type":"array","maxItems":1,"items":criterion},
            "facts":{"type":"array","maxItems":8,"items":criterion},
            "clause":{"type":"string","minLength":1,"maxLength":1024}
        }
    });
    json!({
        "type":"object","additionalProperties":false,"required":["limit","branches"],
        "properties":{
            "limit":{"type":"integer","minimum":0,"maximum":100000,
                     "description":"Number of results requested, including numbers written as words. 0 if unspecified."},
            "branches":{"type":"array","minItems":1,"maxItems":64,"items":branch}
        }
    })
}

/// Use Ferrex's catalog names. A theme is not necessarily a genre.
fn genre_names() -> BTreeSet<&'static str> {
    use ferrex_model::{UiGenre, library::LibraryType};
    [LibraryType::Movies, LibraryType::Series]
        .into_iter()
        .flat_map(UiGenre::for_library_type)
        .map(UiGenre::api_name)
        .chain(["TV Movie"])
        .collect()
}

impl Branch {
    /// Compile only this branch's dated facts. Film premieres use the
    /// release date. Preserve series-run overlap, negation and alternatives.
    fn bind_fields(
        &self,
        expr: &mut QueryExpression,
    ) -> Result<(), QueryValidationError> {
        use QueryExpression::*;
        use QueryPredicate::*;
        let check_genre = |value: &QueryValue| {
            if let QueryValue::Text(name) = value
                && !genre_names()
                    .iter()
                    .any(|genre| genre.eq_ignore_ascii_case(name))
            {
                return Err(QueryValidationError(
                    "Use only a listed genre. Put themes, settings and unofficial genres in story.".into(),
                ));
            }
            Ok(())
        };
        match expr {
            All { expressions } | Any { expressions } => {
                for term in expressions {
                    self.bind_fields(term)?;
                }
            }
            Not { expression } => self.bind_fields(expression)?,
            Predicate { predicate } => match predicate {
                Equal {
                    field: QueryField::Genre,
                    value,
                } => check_genre(value)?,
                In {
                    field: QueryField::Genre,
                    values,
                } => {
                    for value in values {
                        check_genre(value)?;
                    }
                }
                Between { field, .. }
                | Equal { field, .. }
                | In { field, .. } => match (self.kind, *field) {
                    (Kind::Movie, QueryField::FirstAirDate) => {
                        *field = QueryField::ReleaseDate
                    }
                    (Kind::Series, QueryField::ReleaseDate) => {
                        *field = QueryField::FirstAirDate
                    }
                    _ => {}
                },
                _ => {}
            },
        }
        Ok(())
    }

    // A title comparison or story clue can suggest a genre without
    // saying that every result must be tagged that way. Keep that clue
    // in the semantic question. Never weaken catalog-only requests,
    // compound expressions, negative predicates or explicit controls.
    fn genre_proxy(&self, quote: &str, expr: &QueryExpression) -> bool {
        use super::discovery_constraints::{eligibility::GENRE_ALIASES, norm};
        let (
            Some(story),
            QueryExpression::Predicate {
                predicate:
                    QueryPredicate::Equal {
                        field: QueryField::Genre,
                        value: QueryValue::Text(genre),
                    },
            },
        ) = (self.story.first(), expr)
        else {
            return false;
        };
        let words = norm(quote);
        let phrase = format!(" {words} ");
        if phrase.contains(&format!(" {} ", norm(genre)))
            || GENRE_ALIASES.iter().any(|(alias, name)| {
                genre.eq_ignore_ascii_case(name)
                    && phrase.contains(&format!(" {alias} "))
            })
        {
            return false;
        }
        [&story.focus_quote, &story.setting_quote]
            .into_iter()
            .any(|clue| format!(" {} ", norm(clue)).contains(&phrase))
            || words.split_whitespace().any(|w| {
                matches!(w, "like" | "similar" | "unlike" | "vein" | "think")
            })
    }

    fn filter(
        &self,
        mut resolve: impl FnMut(
            QueryEntityKind,
            &str,
        ) -> Result<i64, QueryValidationError>,
    ) -> Result<Option<QueryExpression>, QueryValidationError> {
        // A type applies to the whole alternative. Re-scanning the request
        // for kind words would turn exclusions and comparisons into results.
        let gate = match self.kind {
            Kind::Movie => Some("movie"),
            Kind::Series => Some("series"),
            Kind::Either => None,
        }
        .map(|kind| QueryExpression::Predicate {
            predicate: QueryPredicate::Equal {
                field: QueryField::MediaKind,
                value: QueryValue::Text(kind.into()),
            },
        });
        let mut expressions: Vec<_> = gate.into_iter().collect();
        for condition in &self.catalog {
            let mut expr =
                compile_named_builder(&condition.expression, &mut resolve)?;
            self.bind_fields(&mut expr)?;
            if !self.genre_proxy(&condition.quote, &expr) {
                expressions.push(expr);
            }
        }
        Ok(match expressions.len() {
            0 => None,
            1 => expressions.pop(),
            _ => Some(QueryExpression::All { expressions }),
        })
    }
}

impl MediaIntent {
    pub fn examples(&self) -> impl Iterator<Item = &String> {
        self.branches
            .iter()
            .flat_map(|b| b.story.iter().chain(&b.facts))
            .flat_map(|c| &c.examples)
    }

    /// For an explicit choice between distinct catalog requests the
    /// quotes bind each filter to its branch before evaluating the plan.
    /// A shared quote, negative scope or unmentioned kind is ambiguous.
    /// Leave those, semantic comparisons and later edits to the full plan.
    fn scoped_alternatives(&self, source: &str) -> Option<Vec<Branch>> {
        use super::discovery_constraints::norm;
        static OR: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| {
                regex::Regex::new(r"(?i)\s+or\s+").unwrap()
            });
        if !OR.is_match(source)
            || self.branches.iter().any(|b| {
                !b.facts.is_empty() || !b.story.is_empty() || b.sources != [0]
            })
        {
            return None;
        }
        let mut alternatives = vec![];
        for clause in OR.split(source) {
            let words = norm(clause);
            let mut kinds =
                words.split_whitespace().filter_map(|word| match word {
                    "films" | "movies" => Some(Kind::Movie),
                    "series" | "shows" => Some(Kind::Series),
                    _ => None,
                });
            let kind = kinds.next()?;
            if kinds.next().is_some()
                || words
                    .split_whitespace()
                    .any(|s| matches!(s, "no" | "not" | "except" | "without"))
            {
                return None;
            }
            alternatives.push((
                format!(" {words} "),
                Branch {
                    clause: clause.trim().to_owned(),
                    sources: vec![0],
                    kind,
                    catalog: vec![],
                    story: vec![],
                    facts: vec![],
                },
            ));
        }
        for filter in self.branches.iter().flat_map(|b| &b.catalog) {
            let quote = format!(" {} ", norm(&filter.quote));
            let mut targets =
                alternatives.iter_mut().filter(|(s, _)| s.contains(&quote));
            let (_, branch) = targets.next()?;
            if targets.next().is_some() {
                return None;
            }
            if !branch.catalog.contains(filter) {
                branch.catalog.push(filter.clone());
            }
        }
        alternatives
            .iter()
            .all(|(_, b)| !b.catalog.is_empty() && b.catalog.len() <= 16)
            .then(|| alternatives.into_iter().map(|(_, b)| b).collect())
    }

    /// Parse once before I/O. Never look up an unbounded list or compile
    /// arbitrary text substitutions into the query. Placeholder IDs stay here.
    pub fn names(
        &mut self,
        inputs: &[&str],
    ) -> Result<BTreeSet<Name>, QueryValidationError> {
        use super::discovery_constraints::norm;
        let mut names = BTreeSet::new();
        if let [text] = inputs
            && let Some(scoped) = self.scoped_alternatives(text)
        {
            self.branches = scoped;
        }
        let initial = match (inputs, self.branches.len()) {
            ([text], 1) => declared_setting(text),
            _ => None,
        };
        let inputs: Vec<_> =
            inputs.iter().map(|s| format!(" {} ", norm(s))).collect();
        for branch in &mut self.branches {
            for story in &mut branch.story {
                if story.setting_quote.is_empty() {
                    if let Some(setting) =
                        declared_setting(&story.focus_quote).or(initial)
                    {
                        story.setting_quote = setting.to_owned();
                    }
                } else if let Some(setting) =
                    declared_setting(&story.setting_quote)
                {
                    story.setting_quote = setting.to_owned();
                }
            }
            // A carried-over filter may quote a previous turn exactly
            // even when the model only numbered the latest change. The
            // quoted text itself can bind a unique source in that case.
            for quote in branch
                .story
                .iter()
                .chain(&branch.facts)
                .flat_map(|c| {
                    std::iter::once(&c.focus_quote).chain(
                        (!c.setting_quote.trim().is_empty())
                            .then_some(&c.setting_quote),
                    )
                })
                .chain(branch.catalog.iter().map(|c| &c.quote))
            {
                let quote = norm(quote);
                let mut anchor = quote.as_str();
                // Ignore introductory words on a numeric phrase. Keep
                // the number and all operators, including negation.
                if quote.contains(|c: char| c.is_numeric()) {
                    while let Some((
                        "from" | "in" | "to" | "during" | "the",
                        rest,
                    )) = anchor.split_once(' ')
                    {
                        anchor = rest;
                    }
                }
                let span = format!(" {anchor} ");
                let found = |i: &usize| {
                    !anchor.is_empty()
                        && inputs.get(*i).is_some_and(|s| s.contains(&span))
                };
                if !branch.sources.iter().any(found) {
                    let mut matches = (0..inputs.len()).filter(found);
                    if let (Some(source), None) =
                        (matches.next(), matches.next())
                    {
                        branch.sources.push(source);
                    } else {
                        return Err(QueryValidationError(
                            "Copy a short literal phrase from a numbered input for each quote. Preserve its language and list the relevant source numbers.".into()
                        ));
                    }
                }
            }
            branch.filter(|kind, name| {
                names.insert((kind, name.to_lowercase()));
                Ok(1)
            })?;
        }
        Ok(names)
    }

    pub fn compile(
        self,
        filters: &HardFilters,
        names: &Resolution,
    ) -> Result<CompiledIntent, QueryValidationError> {
        let mut branches = self.branches;
        for branch in &mut branches {
            if let Some(setting) = branch
                .story
                .first()
                .map(|c| &c.setting_quote)
                .filter(|s| !s.is_empty())
            {
                branch.clause =
                    format!("Required setting “{setting}”. {}", branch.clause);
            }
        }
        let summary = branches
            .iter()
            .map(|branch| branch.clause.trim())
            .collect::<Vec<_>>()
            .join(" or ");
        let mut deterministic_filters = Vec::new();
        let mut semantic_criteria = Vec::new();
        let mut clause_mappings = Vec::new();
        let mut sources = Vec::new();
        let mut alternatives = Vec::new();
        for branch in branches {
            let mut terms = Vec::new();
            let mut mapping = DiscoveryClauseMapping {
                clause: branch.clause.clone(),
                filter_ids: Vec::new(),
                criterion_ids: Vec::new(),
            };
            if let Some(expression) = branch.filter(|kind, name| {
                names.get(&(kind, name.to_lowercase())).copied().ok_or_else(
                    || {
                        QueryValidationError(
                            "Catalog identity is unresolved".into(),
                        )
                    },
                )
            })? {
                let id = format!("f{}", deterministic_filters.len());
                mapping.filter_ids.push(id.clone());
                terms.push(PlanExpr::Filter { id: id.clone() });
                deterministic_filters
                    .push(DiscoveryDeterministicFilter { id, expression });
            }
            let story = branch
                .story
                .into_iter()
                .map(|c| (DiscoveryResearchKind::Interpretive, c));
            let facts = branch
                .facts
                .into_iter()
                .map(|c| (DiscoveryResearchKind::Factual, c));
            let mut add = |kind,
                           role: &str,
                           question: String,
                           scope: String,
                           focus: String,
                           avoid| {
                let id = format!("{role}{}", semantic_criteria.len());
                mapping.criterion_ids.push(id.clone());
                terms.push(PlanExpr::Criterion { id: id.clone() });
                let requires = vec![focus];
                let recipe = DiscoveryResearchRecipe {
                    version: 2,
                    kind: Some(kind),
                    question: question.clone(),
                    scope: scope.clone(),
                    required_evidence: requires.clone(),
                    shared_targets: vec![],
                    requires_external_evidence: kind
                        == DiscoveryResearchKind::Factual,
                    obvious_gap_fields: vec![],
                };
                semantic_criteria.push(DiscoverySemanticCriterion {
                    id,
                    question,
                    scope,
                    positive_criteria: requires,
                    negative_criteria: avoid,
                    required_fields: vec![QueryField::Description],
                    research_recipe: Some(recipe),
                });
            };
            for (kind, criterion) in story.chain(facts) {
                let Criterion {
                    question,
                    focus_quote,
                    setting_quote,
                    avoid,
                    ..
                } = criterion;
                // A work can match the style perfectly while missing the
                // setting. Ask for independent judgments of both in one batch.
                if !setting_quote.trim().is_empty() {
                    // The story's setting is part of its interpretation.
                    // Only a separately requested fact requires verification.
                    add(
                        kind,
                        "setting",
                        format!(
                            "Is the story actually set in or during “{setting_quote}”? Judge only this setting."
                        ),
                        "Where or when the story takes place".into(),
                        setting_quote,
                        Vec::new(),
                    );
                }
                add(
                    kind,
                    "c",
                    question,
                    branch.clause.clone(),
                    focus_quote,
                    avoid,
                );
            }
            alternatives.push(match terms.len() {
                0 => {
                    return Err(QueryValidationError(
                        "Each alternative needs a catalog condition or meaning"
                            .into(),
                    ));
                }
                1 => terms.remove(0),
                _ => PlanExpr::All { expressions: terms },
            });
            clause_mappings.push(mapping);
            sources.push(branch.sources);
        }
        let expression = if alternatives.len() == 1 {
            alternatives.remove(0)
        } else {
            PlanExpr::Any {
                expressions: alternatives,
            }
        };
        let classification_disposition = if semantic_criteria.is_empty() {
            DiscoveryClassificationDisposition::Deterministic
        } else if deterministic_filters.is_empty() {
            DiscoveryClassificationDisposition::Semantic
        } else {
            DiscoveryClassificationDisposition::Mixed
        };
        let plan = DiscoveryQueryPlan {
            version: 4,
            logic: Some(DiscoveryPlanLogic {
                result_limit: (self.limit != 0).then_some(self.limit),
                deterministic_filters,
                expression,
                clause_mappings,
                classification_disposition,
            }),
            explicit_filters: filters.clone(),
            hard_filters: filters.clone(),
            semantic_criteria,
            assumptions: vec![DiscoveryAssumption {
                id: "summary".into(),
                interpretation: summary,
            }],
            recognized_clauses: vec![],
            conflicts: vec![],
        };
        Ok(CompiledIntent { plan, sources })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_alternative_cannot_borrow_the_other_sides_genre_or_media_kind() {
        // A real failure shape: the year belongs exclusively to the
        // movie branch, but the model also copied the series genre there.
        let mut draft: MediaIntent = serde_json::from_value(json!({
            "limit":0,"branches":[
                {"kind":"movie","clause":"Features","sources":[0],"story":[],"facts":[],
                    "catalog":[
                        {"quote":"1994","expression":"eq('release_year',1994)"},
                        {"quote":"animated","expression":"eq('genre','Animation')"}
                    ]},
                {"kind":"series","clause":"Shows","sources":[0],"story":[],"facts":[],
                    "catalog":[{"quote":"animated series","expression":"eq('genre','Animation')"}]}
            ]
        })).unwrap();
        draft.names(&["1994 movies or animated series"]).unwrap();
        let plan = draft
            .compile(&HardFilters::default(), &Resolution::new())
            .unwrap();
        let logic = plan.plan.logic.unwrap();
        let accepts = |media: &str, year: i64, genre: &str| {
            let mut row = QueryMetadata::default();
            row.known(
                QueryField::MediaKind,
                vec![QueryValue::Text(media.into())],
            );
            row.known(QueryField::ReleaseYear, vec![QueryValue::Integer(year)]);
            row.known(QueryField::Genre, vec![QueryValue::Text(genre.into())]);
            logic.has_supported_deterministic_branch(&row)
        };
        assert!(accepts("movie", 1994, "Drama"));
        assert!(accepts("series", 2019, "Animation"));
        assert!(!accepts("movie", 2019, "Animation"));
        assert!(!accepts("series", 1994, "Drama"));
    }

    #[test]
    fn revised_range_keeps_prior_exclusion_and_requires_a_source() {
        // The new range supersedes the old one. Its unnumbered exclusion is
        // still anchored in the earlier turn, including the negative.
        let mut intent: MediaIntent = serde_json::from_value(json!({
            "limit": 0, "branches":[{"kind":"movie","clause":"Period films",
                "sources":[0,2],"story":[],"facts":[],
                "catalog":[
                    {"quote":"from the 1970s","expression":"between('release_year',1970,1979)"},
                    {"quote":"no westerns","expression":"not eq('genre','Western')"}
                ]
            }]
        })).unwrap();
        let inputs = ["Films", "1960s, no westerns", "Switch to the 1970s"];
        assert!(intent.names(&inputs).unwrap().is_empty());
        let bound = intent
            .compile(&HardFilters::default(), &Resolution::new())
            .unwrap();
        assert!(bound.sources[0].contains(&1));

        let mut invented: MediaIntent = serde_json::from_value(json!({
            "limit": 0, "branches":[{"kind":"movie","clause":"An extra exclusion",
                "sources":[0,1,2],"story":[],"facts":[],
                "catalog":[{"quote":"no horror","expression":"not eq('genre','Horror')"}]
            }]
        })).unwrap();
        assert!(invented.names(&inputs).is_err());
    }
}
