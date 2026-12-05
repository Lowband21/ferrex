use super::*;
use crate::query::{
    discovery_logic::{
        DiscoveryClassificationDisposition, DiscoveryDeterministicFilter,
    },
    expression::{CreditPredicate, QueryMetadata, TruthValue, compile_builder},
};

fn cast(scopes: Vec<CreditScope>) -> QueryExpression {
    QueryExpression::Predicate {
        predicate: QueryPredicate::Credit {
            credit: CreditPredicate {
                kind: CreditKind::Cast,
                person_id: 7,
                job: None,
                department: None,
                scopes,
            },
        },
    }
}
fn kind(name: &str) -> QueryExpression {
    compile_builder(&format!("eq('media_kind', '{name}')")).unwrap()
}
fn filter(id: &str) -> DiscoveryPlanExpression {
    DiscoveryPlanExpression::Filter { id: id.into() }
}
fn plan(
    filters: Vec<(&str, QueryExpression)>,
    expression: DiscoveryPlanExpression,
) -> DiscoveryPlanLogic {
    DiscoveryPlanLogic {
        result_limit: None,
        deterministic_filters: filters
            .into_iter()
            .map(|(id, expression)| DiscoveryDeterministicFilter {
                id: id.into(),
                expression,
            })
            .collect(),
        expression,
        clause_mappings: vec![],
        classification_disposition:
            DiscoveryClassificationDisposition::Deterministic,
    }
}
fn one(expression: QueryExpression) -> DiscoveryPlanLogic {
    plan(vec![("role", expression)], filter("role"))
}

#[test]
fn unqualified_narrow_cast_rejects_but_manual_query_remains_valid() {
    for scopes in [
        vec![CreditScope::Movie],
        vec![CreditScope::SeriesAggregate],
        vec![CreditScope::Movie, CreditScope::SeriesAggregate],
    ] {
        let expression = cast(scopes);
        expression.validate().unwrap();
        let error = one(expression)
            .validate_credit_scope_branches(&[])
            .unwrap_err();
        assert!(error.0.contains("role"));
        assert!(error.0.contains("scopes=[]"));
        assert!(error.0.contains("do not invent"));
    }
    for scopes in [
        vec![],
        vec![
            CreditScope::Movie,
            CreditScope::SeriesAggregate,
            CreditScope::Episode,
            CreditScope::GuestStar,
        ],
    ] {
        one(cast(scopes))
            .validate_credit_scope_branches(&[])
            .unwrap();
    }
}

#[test]
fn same_expression_and_sibling_filter_gates_are_equivalent() {
    let credit = cast(vec![CreditScope::Movie]);
    one(QueryExpression::All {
        expressions: vec![kind("movie"), credit.clone()],
    })
    .validate_credit_scope_branches(&[])
    .unwrap();
    let filters = vec![("role", credit), ("kind", kind("movie"))];
    let good = plan(
        filters.clone(),
        DiscoveryPlanExpression::All {
            expressions: vec![filter("role"), filter("kind")],
        },
    );
    good.validate_credit_scope_branches(&[]).unwrap();
    let wrong_branch = plan(
        filters,
        DiscoveryPlanExpression::Any {
            expressions: vec![filter("role"), filter("kind")],
        },
    );
    assert!(wrong_branch.validate_credit_scope_branches(&[]).is_err());
}

#[test]
fn movie_gate_does_not_leak_between_any_branches_or_references() {
    let filters = vec![
        ("role", cast(vec![CreditScope::Movie])),
        ("kind", kind("movie")),
    ];
    let guarded = DiscoveryPlanExpression::All {
        expressions: vec![filter("kind"), filter("role")],
    };
    let logic = plan(
        filters,
        DiscoveryPlanExpression::Any {
            expressions: vec![guarded, filter("role")],
        },
    );
    assert!(logic.validate_credit_scope_branches(&[]).is_err());
    let inner_or = QueryExpression::Any {
        expressions: vec![
            kind("movie"),
            compile_builder("eq('genre', 'Drama')").unwrap(),
        ],
    };
    assert!(
        one(QueryExpression::All {
            expressions: vec![inner_or, cast(vec![CreditScope::Movie])]
        })
        .validate_credit_scope_branches(&[])
        .is_err()
    );
}

#[test]
fn immutable_global_kind_gate_must_cover_the_actual_allowed_scope() {
    let logic = one(cast(vec![CreditScope::Movie]));
    logic
        .validate_credit_scope_branches(&[IntelligenceMediaKind::Movie])
        .unwrap();
    assert!(
        logic
            .validate_credit_scope_branches(&[
                IntelligenceMediaKind::Movie,
                IntelligenceMediaKind::Series
            ])
            .is_err()
    );
    assert!(
        logic
            .validate_credit_scope_branches(&[IntelligenceMediaKind::Series])
            .is_err()
    );
    one(cast(vec![CreditScope::SeriesAggregate]))
        .validate_credit_scope_branches(&[IntelligenceMediaKind::Series])
        .unwrap();
}

#[test]
fn explicit_series_episode_and_guest_roles_keep_their_deliberate_scope() {
    for (name, scopes) in [
        ("series", vec![CreditScope::SeriesAggregate]),
        ("series", vec![CreditScope::GuestStar]),
        ("episode", vec![CreditScope::Episode]),
    ] {
        one(QueryExpression::All {
            expressions: vec![kind(name), cast(scopes)],
        })
        .validate_credit_scope_branches(&[])
        .unwrap();
    }
    // A deliberately episode/guest-scoped role is not an unqualified cast
    // default. This fresh-planning guard does not broaden or prohibit it.
    for scope in [CreditScope::Episode, CreditScope::GuestStar] {
        one(cast(vec![scope]))
            .validate_credit_scope_branches(&[])
            .unwrap();
    }
}

#[test]
fn negated_kind_does_not_prove_a_positive_gate_and_unknown_stays_unknown() {
    let not_credit = QueryExpression::Not {
        expression: Box::new(cast(vec![CreditScope::Movie])),
    };
    let expression = QueryExpression::All {
        expressions: vec![kind("movie"), not_credit.clone()],
    };
    one(expression.clone())
        .validate_credit_scope_branches(&[])
        .unwrap();
    let mut metadata = QueryMetadata::default();
    metadata.known(
        QueryField::MediaKind,
        vec![QueryValue::Text("movie".into())],
    );
    assert_eq!(expression.evaluate(&metadata).truth, TruthValue::Unknown);
    let invalid = QueryExpression::All {
        expressions: vec![
            QueryExpression::Not {
                expression: Box::new(kind("movie")),
            },
            not_credit.clone(),
        ],
    };
    assert!(one(invalid).validate_credit_scope_branches(&[]).is_err());
    // De Morgan's equivalent positive movie gate is accepted without DNF.
    let equivalent = QueryExpression::Not {
        expression: Box::new(QueryExpression::Any {
            expressions: vec![
                QueryExpression::Not {
                    expression: Box::new(kind("movie")),
                },
                cast(vec![CreditScope::Movie]),
            ],
        }),
    };
    one(equivalent.clone())
        .validate_credit_scope_branches(&[])
        .unwrap();
    assert_eq!(equivalent.evaluate(&metadata).truth, TruthValue::Unknown);
    // A negated conjunction cannot export its positive kind term as a gate.
    assert!(
        one(QueryExpression::Not {
            expression: Box::new(QueryExpression::All {
                expressions: vec![
                    kind("movie"),
                    cast(vec![CreditScope::Movie])
                ]
            })
        })
        .validate_credit_scope_branches(&[])
        .is_err()
    );
}

#[test]
fn membership_gate_is_exact_and_credit_presence_is_never_a_gate() {
    // Membership uses the same exact kind restriction as equality.
    let gate = QueryExpression::Predicate {
        predicate: QueryPredicate::In {
            field: QueryField::MediaKind,
            values: vec![QueryValue::Text("movie".into())],
        },
    };
    one(QueryExpression::All {
        expressions: vec![gate, cast(vec![CreditScope::Movie])],
    })
    .validate_credit_scope_branches(&[])
    .unwrap();
    let unrelated = cast(vec![]);
    assert!(
        one(QueryExpression::All {
            expressions: vec![unrelated, cast(vec![CreditScope::Movie])]
        })
        .validate_credit_scope_branches(&[])
        .is_err()
    );
}
