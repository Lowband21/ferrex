use super::*;
use crate::query::{
    discovery_logic::{
        DiscoveryClassificationDisposition, DiscoveryClauseMapping,
        DiscoveryDeterministicFilter, DiscoveryPlanExpression,
    },
    expression::{
        CreditCoverage, CreditKind, CreditScope, QueryCredit, QueryExpression,
        QueryField, QueryMetadata, QueryValue, TruthValue, compile_builder,
    },
};

fn reference(id: &str) -> DiscoveryPlanExpression {
    DiscoveryPlanExpression::Filter { id: id.into() }
}
fn kind(name: &str) -> QueryExpression {
    compile_builder(&format!("eq('media_kind','{name}')")).unwrap()
}
fn director() -> QueryExpression {
    compile_builder("credit(person=7,kind='crew',job='Director')").unwrap()
}
fn one(expression: QueryExpression, clause: &str) -> DiscoveryPlanLogic {
    DiscoveryPlanLogic {
        result_limit: None,
        deterministic_filters: vec![DiscoveryDeterministicFilter {
            id: "director".into(),
            expression,
        }],
        expression: reference("director"),
        clause_mappings: vec![DiscoveryClauseMapping {
            clause: clause.into(),
            filter_ids: vec!["director".into()],
            criterion_ids: vec![],
        }],
        classification_disposition:
            DiscoveryClassificationDisposition::Deterministic,
    }
}
fn mixed(gated: bool) -> DiscoveryPlanLogic {
    let mut plan = one(
        if gated {
            QueryExpression::All {
                expressions: vec![kind("movie"), director()],
            }
        } else {
            director()
        },
        "Nolan films",
    );
    plan.deterministic_filters
        .push(DiscoveryDeterministicFilter {
            id: "actor".into(),
            expression: compile_builder("credit(person=11,kind='cast')")
                .unwrap(),
        });
    plan.expression = DiscoveryPlanExpression::Any {
        expressions: vec![
            reference("director"),
            DiscoveryPlanExpression::All {
                expressions: vec![
                    reference("actor"),
                    DiscoveryPlanExpression::Criterion {
                        id: "serious".into(),
                    },
                ],
            },
        ],
    };
    plan.clause_mappings.push(DiscoveryClauseMapping {
        clause: "serious acting roles".into(),
        filter_ids: vec!["actor".into()],
        criterion_ids: vec!["serious".into()],
    });
    plan.classification_disposition = DiscoveryClassificationDisposition::Mixed;
    plan
}
fn series(actor_guest: bool) -> QueryMetadata {
    let mut metadata = QueryMetadata::default();
    metadata.known(
        QueryField::MediaKind,
        vec![QueryValue::Text("series".into())],
    );
    for scope in [
        CreditScope::SeriesAggregate,
        CreditScope::Episode,
        CreditScope::GuestStar,
    ] {
        metadata.complete_credit_scopes.insert(CreditCoverage {
            kind: CreditKind::Cast,
            scope,
        });
    }
    metadata.credits.push(QueryCredit {
        person_id: 7,
        name: "Director witness".into(),
        order: None,
        episode_count: None,
        total_episode_count: None,
        kind: CreditKind::Crew,
        job: Some("Director".into()),
        department: None,
        character: None,
        scope: CreditScope::SeriesAggregate,
        credit_id: Some("director-witness".into()),
        episode_id: None,
    });
    if actor_guest {
        metadata.credits.push(QueryCredit {
            person_id: 11,
            name: "Actor witness".into(),
            order: None,
            episode_count: Some(1),
            total_episode_count: Some(8),
            kind: CreditKind::Cast,
            job: None,
            department: None,
            character: Some("Guest role".into()),
            scope: CreditScope::GuestStar,
            credit_id: Some("guest-witness".into()),
            episode_id: Some(uuid::Uuid::from_u128(21)),
        });
    }
    metadata
}

#[test]
fn bare_director_series_counterexample_rejects_fresh_plan_but_manual_ast_stays_valid()
 {
    let plan = mixed(false);
    plan.deterministic_filters[0].expression.validate().unwrap();
    assert_eq!(
        plan.evaluate(&series(false), &BTreeMap::new()).truth,
        TruthValue::True
    );
    let error = plan
        .validate_explicit_media_kind_clauses(
            "Nolan films OR serious acting roles",
            &[],
        )
        .unwrap_err();
    assert!(
        error
            .0
            .contains("Explicit media-kind clause \"Nolan films\"")
    );
    assert!(error.0.contains("media_kind=\"movie\""));
    assert!(error.0.contains("mapped filter \"director\""));
}

#[test]
fn gated_director_or_broad_guest_actor_preserves_whole_branch_meaning() {
    let plan = mixed(true);
    plan.validate_explicit_media_kind_clauses(
        "Nolan films OR serious acting roles",
        &[],
    )
    .unwrap();
    assert_eq!(
        plan.evaluate(&series(false), &BTreeMap::new()).truth,
        TruthValue::False
    );
    assert_eq!(
        plan.evaluate(&series(true), &BTreeMap::new()).truth,
        TruthValue::Unknown
    );
    assert_eq!(
        plan.evaluate(
            &series(true),
            &BTreeMap::from([("serious".into(), TruthValue::True)])
        )
        .truth,
        TruthValue::True
    );
}

#[test]
fn sibling_conjunction_kind_gate_covers_mapped_filter_and_criterion() {
    let mut plan = one(director(), "movies with serious roles");
    plan.deterministic_filters
        .push(DiscoveryDeterministicFilter {
            id: "kind".into(),
            expression: kind("movie"),
        });
    plan.clause_mappings[0].filter_ids.push("kind".into());
    plan.clause_mappings[0].criterion_ids.push("serious".into());
    plan.expression = DiscoveryPlanExpression::All {
        expressions: vec![
            reference("kind"),
            reference("director"),
            DiscoveryPlanExpression::Criterion {
                id: "serious".into(),
            },
        ],
    };
    plan.validate_explicit_media_kind_clauses("Movies with serious roles", &[])
        .unwrap();
    plan.expression = DiscoveryPlanExpression::Any {
        expressions: vec![
            reference("kind"),
            DiscoveryPlanExpression::All {
                expressions: vec![
                    reference("director"),
                    DiscoveryPlanExpression::Criterion {
                        id: "serious".into(),
                    },
                ],
            },
        ],
    };
    assert!(
        plan.validate_explicit_media_kind_clauses(
            "Movies with serious roles",
            &[]
        )
        .is_err()
    );
}

#[test]
fn gate_never_leaks_into_a_second_occurrence_or_inner_disjunction() {
    let mut plan = mixed(true);
    if let DiscoveryPlanExpression::Any { expressions } = &mut plan.expression {
        expressions.push(reference("director"));
    }
    // A repeated already-gated whole filter is safe at both occurrences.
    plan.validate_explicit_media_kind_clauses(
        "Nolan films OR serious acting roles",
        &[],
    )
    .unwrap();
    let mut plan = mixed(false);
    plan.deterministic_filters
        .push(DiscoveryDeterministicFilter {
            id: "kind".into(),
            expression: kind("movie"),
        });
    if let DiscoveryPlanExpression::Any { expressions } = &mut plan.expression {
        expressions[0] = DiscoveryPlanExpression::All {
            expressions: vec![reference("kind"), reference("director")],
        };
        expressions.push(reference("director"));
    }
    assert!(
        plan.validate_explicit_media_kind_clauses(
            "Nolan films OR serious acting roles",
            &[]
        )
        .is_err()
    );
    let inner = QueryExpression::All {
        expressions: vec![
            QueryExpression::Any {
                expressions: vec![kind("movie"), kind("series")],
            },
            director(),
        ],
    };
    assert!(
        one(inner, "Nolan films")
            .validate_explicit_media_kind_clauses("Nolan films", &[])
            .is_err()
    );
}

#[test]
fn negated_kind_is_not_positive_scope_and_double_negation_keeps_polarity() {
    let wrong = QueryExpression::All {
        expressions: vec![
            QueryExpression::Not {
                expression: Box::new(kind("movie")),
            },
            director(),
        ],
    };
    assert!(
        one(wrong, "Nolan films")
            .validate_explicit_media_kind_clauses("Nolan films", &[])
            .is_err()
    );
    let gate = QueryExpression::Not {
        expression: Box::new(QueryExpression::Not {
            expression: Box::new(kind("movie")),
        }),
    };
    one(
        QueryExpression::All {
            expressions: vec![gate, director()],
        },
        "Nolan films",
    )
    .validate_explicit_media_kind_clauses("Nolan films", &[])
    .unwrap();
    assert!(compile_builder("eq('media_kind','unrecognized')").is_err());
    let non_movie_kind = kind("episode");
    assert!(
        one(
            QueryExpression::All {
                expressions: vec![
                    QueryExpression::Not {
                        expression: Box::new(non_movie_kind)
                    },
                    director()
                ]
            },
            "Nolan films"
        )
        .validate_explicit_media_kind_clauses("Nolan films", &[])
        .is_err()
    );
}

#[test]
fn explicit_exclusion_covers_its_cue_without_forcing_positive_kind() {
    let mut plan = one(kind("movie"), "exclude movies");
    plan.expression = DiscoveryPlanExpression::Not {
        expression: Box::new(reference("director")),
    };
    plan.validate_explicit_media_kind_clauses("Exclude movies", &[])
        .unwrap();
    assert_eq!(
        plan.evaluate(&series(false), &BTreeMap::new()).truth,
        TruthValue::True
    );
    // A twice-negated reference is positive again and must restrict its kind.
    let mut positive = one(director(), "Nolan films");
    positive.expression = DiscoveryPlanExpression::Not {
        expression: Box::new(DiscoveryPlanExpression::Not {
            expression: Box::new(reference("director")),
        }),
    };
    assert!(
        positive
            .validate_explicit_media_kind_clauses("Nolan films", &[])
            .is_err()
    );
}

#[test]
fn immutable_controls_must_restrict_to_the_requested_kind() {
    let plan = one(director(), "Nolan films");
    plan.validate_explicit_media_kind_clauses(
        "Nolan films",
        &[IntelligenceMediaKind::Movie],
    )
    .unwrap();
    for kinds in [
        vec![IntelligenceMediaKind::Series],
        vec![IntelligenceMediaKind::Movie, IntelligenceMediaKind::Series],
    ] {
        assert!(
            plan.validate_explicit_media_kind_clauses("Nolan films", &kinds)
                .is_err()
        );
    }
    one(kind("series"), "dramatic series")
        .validate_explicit_media_kind_clauses("Dramatic series", &[])
        .unwrap();
}

#[test]
fn grounding_uses_complete_actual_fragment_with_only_declared_synonyms() {
    let plan = one(kind("movie"), "Nolan films");
    plan.validate_explicit_media_kind_clauses(
        "Show NOLAN movies, or other works",
        &[],
    )
    .unwrap();
    let error = plan
        .validate_explicit_media_kind_clauses(
            "Acting roles and films by someone else",
            &[],
        )
        .unwrap_err();
    assert!(error.0.contains("not a grounded request fragment"));
    assert!(
        one(kind("movie"), "movies from the eighties")
            .validate_explicit_media_kind_clauses(
                "Movies released in the 1980s",
                &[]
            )
            .is_err()
    );
}

#[test]
fn omitted_scope_words_and_uncovered_second_occurrence_reject() {
    let plan = one(kind("movie"), "Nolan");
    let error = plan
        .validate_explicit_media_kind_clauses("Nolan films", &[])
        .unwrap_err();
    assert!(error.0.contains(
        "request cue \"films\" at token 2 lacks a grounded clause mapping"
    ));
    let plan = one(kind("movie"), "Nolan films");
    let error = plan
        .validate_explicit_media_kind_clauses(
            "Nolan films and Alice movies",
            &[],
        )
        .unwrap_err();
    assert!(error.0.contains("request cue \"movies\" at token 5"));
}

#[test]
fn genre_film_noir_is_not_a_movie_restriction() {
    one(director(), "film noir")
        .validate_explicit_media_kind_clauses(
            "Film noir with dramatic roles",
            &[],
        )
        .unwrap();
    assert!(
        one(director(), "film noir movies")
            .validate_explicit_media_kind_clauses("Film noir movies", &[])
            .is_err()
    );
}

#[test]
fn mixed_kind_and_reused_leaf_scope_are_visibly_ambiguous() {
    let error = one(kind("movie"), "movies or series")
        .validate_explicit_media_kind_clauses("Movies or series", &[])
        .unwrap_err();
    assert!(error.0.contains("Ambiguous explicit media-kind clause"));
    let mut plan = one(kind("movie"), "movies");
    plan.clause_mappings.push(DiscoveryClauseMapping {
        clause: "series".into(),
        filter_ids: vec!["director".into()],
        criterion_ids: vec![],
    });
    assert!(
        plan.validate_explicit_media_kind_clauses("Movies or series", &[])
            .unwrap_err()
            .0
            .contains("conflicting explicit media-kind clauses")
    );
    let error = one(kind("movie"), "Nolan films or dramatic acting roles")
        .validate_explicit_media_kind_clauses(
            "Nolan films OR dramatic acting roles",
            &[],
        )
        .unwrap_err();
    assert!(
        error.0.contains(
            "Ambiguous explicit media-kind clause contains literal OR"
        )
    );
}
