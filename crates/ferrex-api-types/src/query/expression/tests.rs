use super::*;
use crate::api::types::semantic_discovery::DiscoverySemanticCriterion;
use crate::query::discovery_logic::*;
fn movie() -> QueryMetadata {
    let mut m = QueryMetadata::default();
    m.known(
        QueryField::MediaKind,
        vec![QueryValue::Text("movie".into())],
    );
    m
}
fn credit(person: i64, job: &str) -> QueryCredit {
    QueryCredit {
        person_id: person,
        order: None,
        episode_count: None,
        total_episode_count: None,
        name: format!("Person {person}"),
        kind: CreditKind::Crew,
        job: Some(job.into()),
        department: Some("Production".into()),
        character: None,
        scope: CreditScope::Movie,
        credit_id: None,
        episode_id: None,
    }
}
#[test]
fn model_names_stay_bound_to_their_entity_kind_and_never_author_ids() {
    let resolve = |kind, name: &str| match (kind, name) {
        (QueryEntityKind::Person, "Jordan") => Ok(71),
        (QueryEntityKind::ProductionCompany, "Jordan") => Ok(52),
        _ => Err(QueryValidationError("No unique match".into())),
    };
    let plan = compile_named_builder("and(credit(person='Jordan', kind='cast'), not eq('production_company_id', 'Jordan'))",resolve).unwrap();
    assert_eq!(plan,compile_builder("credit(person=71, kind='cast') and not eq('production_company_id', 52)").unwrap());
    for expression in [
        "credit(person=71,kind='cast')",
        "eq('production_company_id',52)",
        "one_of('network_id',[14,16])",
        "not credit(person='Unresolved',kind='cast')",
    ] {
        assert!(
            compile_named_builder(expression, resolve).is_err(),
            "{expression}"
        );
    }
}

#[test]
fn unknown_remains_unknown_under_negation() {
    let expr =
        compile_builder("not one_of('genre', ['Horror', 'Comedy'])").unwrap();
    let mut m = movie();
    assert_eq!(expr.evaluate(&m).truth, TruthValue::Unknown);
    m.observed(QueryField::Genre, vec![]);
    assert_eq!(expr.evaluate(&m).truth, TruthValue::Unknown);
    m.known(QueryField::Genre, vec![]);
    assert_eq!(expr.evaluate(&m).truth, TruthValue::True);
    m.observed(QueryField::Genre, vec![QueryValue::Text("Horror".into())]);
    assert_eq!(expr.evaluate(&m).truth, TruthValue::False);
}
#[test]
fn same_credit_does_not_join_two_people_or_roles() {
    let expr = compile_builder("credit(person=7, kind='crew', job='Producer')")
        .unwrap();
    let mut m = movie();
    m.credits = vec![credit(7, "Director"), credit(8, "Producer")];
    m.complete_credit_scopes.insert(CreditCoverage {
        kind: CreditKind::Crew,
        scope: CreditScope::Movie,
    });
    assert_eq!(expr.evaluate(&m).truth, TruthValue::False);
    let excluded =
        compile_builder("not credit(person=7, kind='crew', job='Producer')")
            .unwrap();
    assert_eq!(excluded.evaluate(&m).truth, TruthValue::True);
    m.credits.push(credit(7, "Producer"));
    assert_eq!(excluded.evaluate(&m).truth, TruthValue::False);
}
#[test]
fn era_uses_series_overlap_and_explicit_premiere() {
    let e = compile_builder("era(1980, 1989) or era(2000, 2009)").unwrap();
    let mut m = QueryMetadata::default();
    m.known(
        QueryField::MediaKind,
        vec![QueryValue::Text("series".into())],
    );
    m.known(
        QueryField::FirstAirDate,
        vec![QueryValue::Date("1978-01-01".into())],
    );
    m.known(
        QueryField::LastAirDate,
        vec![QueryValue::Date("1982-01-01".into())],
    );
    assert_eq!(e.evaluate(&m).truth, TruthValue::True);
    assert_eq!(
        compile_builder("premiered(1980,1989)")
            .unwrap()
            .evaluate(&m)
            .truth,
        TruthValue::False
    );
    m.known(
        QueryField::FirstAirDate,
        vec![QueryValue::Date("1992-01-01".into())],
    );
    m.known(
        QueryField::LastAirDate,
        vec![QueryValue::Date("1995-01-01".into())],
    );
    assert_eq!(e.evaluate(&m).truth, TruthValue::False);
    m.fields.remove(&QueryField::LastAirDate);
    assert_eq!(e.evaluate(&m).truth, TruthValue::Unknown);
}
#[test]
fn actor_series_includes_verified_guests_and_preserves_scope() {
    let e = compile_builder("credit(person=7,kind='cast')").unwrap();
    let mut m = QueryMetadata::default();
    m.known(
        QueryField::MediaKind,
        vec![QueryValue::Text("series".into())],
    );
    let mut c = credit(7, "Actor");
    c.kind = CreditKind::Cast;
    c.scope = CreditScope::GuestStar;
    c.episode_id = Some(uuid::Uuid::new_v4());
    m.credits.push(c);
    let result = e.evaluate(&m);
    assert_eq!(result.truth, TruthValue::True);
    assert!(result.matched_facts[0].contains("guest_star"));
    assert!(result.matched_facts[0].contains("episode"));
    m.credits.clear();
    m.complete_credit_scopes.insert(CreditCoverage {
        kind: CreditKind::Cast,
        scope: CreditScope::SeriesAggregate,
    });
    assert_eq!(e.evaluate(&m).truth, TruthValue::Unknown);
}

fn cast_in_scopes(scopes: Vec<CreditScope>) -> QueryExpression {
    QueryExpression::Predicate {
        predicate: QueryPredicate::Credit {
            credit: CreditPredicate {
                person_id: 7,
                kind: CreditKind::Cast,
                job: None,
                department: None,
                scopes,
            },
        },
    }
}

fn every_credit_scope() -> Vec<CreditScope> {
    vec![
        CreditScope::Movie,
        CreditScope::SeriesAggregate,
        CreditScope::Episode,
        CreditScope::GuestStar,
    ]
}

fn complete_cast(metadata: &mut QueryMetadata, scope: CreditScope) {
    metadata.complete_credit_scopes.insert(CreditCoverage {
        kind: CreditKind::Cast,
        scope,
    });
}

#[test]
fn credit_scope_union_uses_complete_movie_coverage_and_negation() {
    let expression = cast_in_scopes(every_credit_scope());
    let excluded = QueryExpression::Not {
        expression: Box::new(expression.clone()),
    };
    let mut metadata = movie();
    assert_eq!(expression.evaluate(&metadata).truth, TruthValue::Unknown);
    assert_eq!(excluded.evaluate(&metadata).truth, TruthValue::Unknown);
    complete_cast(&mut metadata, CreditScope::Movie);
    assert_eq!(expression.evaluate(&metadata).truth, TruthValue::False);
    assert_eq!(excluded.evaluate(&metadata).truth, TruthValue::True);
    assert!(expression.evaluate(&metadata).missing_fields.is_empty());

    let mut credited = credit(7, "Actor");
    credited.kind = CreditKind::Cast;
    metadata.credits.push(credited);
    assert_eq!(expression.evaluate(&metadata).truth, TruthValue::True);
    assert_eq!(excluded.evaluate(&metadata).truth, TruthValue::False);
}

#[test]
fn credit_scope_union_preserves_missing_series_guest_coverage() {
    let expression = cast_in_scopes(every_credit_scope());
    let excluded = QueryExpression::Not {
        expression: Box::new(expression.clone()),
    };
    let mut metadata = QueryMetadata::default();
    metadata.known(
        QueryField::MediaKind,
        vec![QueryValue::Text("series".into())],
    );
    complete_cast(&mut metadata, CreditScope::SeriesAggregate);
    complete_cast(&mut metadata, CreditScope::Episode);
    assert_eq!(expression.evaluate(&metadata).truth, TruthValue::Unknown);
    assert_eq!(excluded.evaluate(&metadata).truth, TruthValue::Unknown);
    let mut guest = credit(7, "Actor");
    guest.kind = CreditKind::Cast;
    guest.scope = CreditScope::GuestStar;
    guest.episode_id = Some(uuid::Uuid::new_v4());
    metadata.credits.push(guest);
    assert_eq!(expression.evaluate(&metadata).truth, TruthValue::True);
    metadata.credits.clear();
    complete_cast(&mut metadata, CreditScope::GuestStar);
    assert_eq!(expression.evaluate(&metadata).truth, TruthValue::False);
    assert_eq!(excluded.evaluate(&metadata).truth, TruthValue::True);
    // A series never needs coverage of a movie endpoint to prove this absence.
    assert!(!metadata.complete_credit_scopes.contains(&CreditCoverage {
        kind: CreditKind::Cast,
        scope: CreditScope::Movie,
    }));
}

#[test]
fn credit_scope_unknown_or_incomplete_kind_cannot_prune_missing_scopes() {
    let mut metadata = QueryMetadata::default();
    for scope in [
        CreditScope::SeriesAggregate,
        CreditScope::Episode,
        CreditScope::GuestStar,
    ] {
        complete_cast(&mut metadata, scope);
    }
    for scopes in [vec![], every_credit_scope()] {
        let expression = cast_in_scopes(scopes);
        assert_eq!(expression.evaluate(&metadata).truth, TruthValue::Unknown);
        let excluded = QueryExpression::Not {
            expression: Box::new(expression.clone()),
        };
        assert_eq!(excluded.evaluate(&metadata).truth, TruthValue::Unknown);
        metadata.observed(
            QueryField::MediaKind,
            vec![QueryValue::Text("series".into())],
        );
        assert_eq!(expression.evaluate(&metadata).truth, TruthValue::Unknown);
        assert_eq!(excluded.evaluate(&metadata).truth, TruthValue::Unknown);
        metadata.fields.remove(&QueryField::MediaKind);
    }
    let mut guest = credit(7, "Actor");
    guest.kind = CreditKind::Cast;
    guest.scope = CreditScope::GuestStar;
    metadata.credits.push(guest);
    assert_eq!(
        cast_in_scopes(every_credit_scope())
            .evaluate(&metadata)
            .truth,
        TruthValue::True,
    );
}

#[test]
fn incompatible_credit_scope_is_false_only_with_complete_known_kind() {
    let expression = cast_in_scopes(vec![CreditScope::Movie]);
    let excluded = QueryExpression::Not {
        expression: Box::new(expression.clone()),
    };
    let mut metadata = QueryMetadata::default();
    assert_eq!(expression.evaluate(&metadata).truth, TruthValue::Unknown);
    metadata.observed(
        QueryField::MediaKind,
        vec![QueryValue::Text("series".into())],
    );
    assert_eq!(expression.evaluate(&metadata).truth, TruthValue::Unknown);
    assert_eq!(excluded.evaluate(&metadata).truth, TruthValue::Unknown);
    metadata.known(
        QueryField::MediaKind,
        vec![QueryValue::Text("series".into())],
    );
    assert_eq!(expression.evaluate(&metadata).truth, TruthValue::False);
    assert_eq!(excluded.evaluate(&metadata).truth, TruthValue::True);
    metadata.known(
        QueryField::MediaKind,
        vec![QueryValue::Text("unrecognized".into())],
    );
    assert_eq!(expression.evaluate(&metadata).truth, TruthValue::Unknown);
}

#[test]
fn builder_rejects_code_unknown_fields_and_ill_typed_predicates() {
    for value in [
        "__import__('os')",
        "eq('nonexistent', 3)",
        "between('genre',1,2)",
        "eq('release_date','2020-02-30')",
        "credit(person='Some Name',kind='cast')",
        "eq('rating',11)",
        "eq('runtime_minutes',30); exec('x')",
    ] {
        assert!(compile_builder(value).is_err(), "{value}");
    }
}
#[test]
fn equivalent_builder_ast_and_serialization_have_identical_results() {
    let e=compile_builder("eq('media_kind','movie') and (between('release_year',1980,1989) or between('release_year',2000,2009))").unwrap();
    let e2=compile_builder("all(eq('media_kind','movie'), any(between('release_year',1980,1989),between('release_year',2000,2009)))").unwrap();
    let decoded: QueryExpression =
        serde_json::from_value(serde_json::to_value(&e2).unwrap()).unwrap();
    for year in [1979, 1980, 1989, 1990, 2000, 2009, 2010] {
        let mut m = movie();
        m.known(QueryField::ReleaseYear, vec![QueryValue::Integer(year)]);
        assert_eq!(e.evaluate(&m).truth, decoded.evaluate(&m).truth);
    }
}
#[test]
fn deterministic_or_branch_bypasses_irrelevant_semantic_questions() {
    let logic = DiscoveryPlanLogic {
        result_limit: None,
        deterministic_filters: vec![
            DiscoveryDeterministicFilter {
                id: "director".into(),
                expression: compile_builder(
                    "credit(person=7,kind='crew',job='Director')",
                )
                .unwrap(),
            },
            DiscoveryDeterministicFilter {
                id: "actor".into(),
                expression: compile_builder("credit(person=8,kind='cast')")
                    .unwrap(),
            },
        ],
        expression: DiscoveryPlanExpression::Any {
            expressions: vec![
                DiscoveryPlanExpression::Filter {
                    id: "director".into(),
                },
                DiscoveryPlanExpression::All {
                    expressions: vec![
                        DiscoveryPlanExpression::Filter { id: "actor".into() },
                        DiscoveryPlanExpression::Criterion {
                            id: "serious_role".into(),
                        },
                    ],
                },
            ],
        },
        clause_mappings: vec![
            DiscoveryClauseMapping {
                clause: "films directed by person 7".into(),
                filter_ids: vec!["director".into()],
                criterion_ids: vec![],
            },
            DiscoveryClauseMapping {
                clause: "serious roles played by person 8".into(),
                filter_ids: vec!["actor".into()],
                criterion_ids: vec!["serious_role".into()],
            },
        ],
        classification_disposition: DiscoveryClassificationDisposition::Mixed,
    };
    let criteria = vec![DiscoverySemanticCriterion {
        research_recipe: None,
        id: "serious_role".into(),
        question: "Is this person's role serious?".into(),
        ..Default::default()
    }];
    logic.validate(&criteria).unwrap();
    let mut m = movie();
    m.credits.push(credit(7, "Director"));
    let result = logic.evaluate(&m, &BTreeMap::new());
    assert_eq!(result.truth, TruthValue::True);
    assert!(result.deterministic_match);
    assert!(result.pending_criteria.is_empty());
    m.credits.clear();
    m.complete_credit_scopes.insert(CreditCoverage {
        kind: CreditKind::Crew,
        scope: CreditScope::Movie,
    });
    m.complete_credit_scopes.insert(CreditCoverage {
        kind: CreditKind::Cast,
        scope: CreditScope::Movie,
    });
    assert_eq!(
        logic.evaluate(&m, &BTreeMap::new()).truth,
        TruthValue::False
    );
    let mut actor = credit(8, "Actor");
    actor.kind = CreditKind::Cast;
    m.credits.push(actor);
    let result = logic.evaluate(&m, &BTreeMap::new());
    assert_eq!(result.truth, TruthValue::Unknown);
    assert_eq!(
        result.pending_criteria,
        BTreeSet::from(["serious_role".into()])
    );
    let answers = BTreeMap::from([("serious_role".into(), TruthValue::True)]);
    let result = logic.evaluate(&m, &answers);
    assert_eq!(result.truth, TruthValue::True);
    assert!(!result.deterministic_match);
}

#[test]
fn snapshot_coverage_retains_empty_vs_unknown_and_series_scope() {
    use serde_json::json;
    let m=metadata_from_snapshot("series",&json!({"name":"Long-running series","first_air_date":"1975-01-01","last_air_date":"1984-01-01","genres":[],"episode_run_time":[45],"metadata_coverage":[{"field":"genres","scope":"series","fetched_at":chrono::Utc::now().timestamp()},{"field":"series_dates","scope":"series","fetched_at":chrono::Utc::now().timestamp()},{"field":"episode_run_time","scope":"series","fetched_at":chrono::Utc::now().timestamp()},{"field":"cast","scope":"series_aggregate","fetched_at":chrono::Utc::now().timestamp()}],"cast":[]})).unwrap();
    assert_eq!(
        compile_builder("not eq('genre','Horror')")
            .unwrap()
            .evaluate(&m)
            .truth,
        TruthValue::True
    );
    assert_eq!(
        compile_builder("not eq('keyword','violence')")
            .unwrap()
            .evaluate(&m)
            .truth,
        TruthValue::Unknown
    );
    assert_eq!(
        compile_builder("era(1980,1989)")
            .unwrap()
            .evaluate(&m)
            .truth,
        TruthValue::True
    );
    assert_eq!(
        compile_builder("not credit(person=7,kind='cast')")
            .unwrap()
            .evaluate(&m)
            .truth,
        TruthValue::Unknown
    );
    assert_eq!(
        compile_builder(
            "not credit(person=7,kind='cast',scope='series_aggregate')"
        )
        .unwrap()
        .evaluate(&m)
        .truth,
        TruthValue::True
    );
}
#[test]
fn discover_and_library_controls_use_identical_expression_semantics() {
    use crate::query::types::MediaQuery;
    let expression = compile_builder(
        "era(1980,1989) and not credit(person=7,kind='crew',job='Producer')",
    )
    .unwrap();
    let query = MediaQuery {
        expression: Some(expression.clone()),
        ..Default::default()
    };
    let library = library_expression(&query).unwrap();
    for complete in [false, true] {
        for year in [1970, 1985, 1990] {
            let m=metadata_from_snapshot("movie",&serde_json::json!({"release_date":format!("{year}-01-01"),"crew":[{"id":7,"name":"Person","job":"Director","department":"Directing"}],"metadata_coverage":if complete{serde_json::json!([{"field":"crew","scope":"movie","fetched_at":chrono::Utc::now().timestamp()},{"field":"release_date","scope":"movie","fetched_at":chrono::Utc::now().timestamp()}])}else{serde_json::json!([])}})).unwrap();
            assert_eq!(
                expression.evaluate(&m).truth,
                library.evaluate(&m).truth
            );
        }
    }
}

#[test]
fn stale_coverage_cannot_prove_absence_but_preserves_observed_witnesses() {
    use serde_json::json;
    let stale = chrono::Utc::now().timestamp() - 31 * 24 * 60 * 60;
    let m=metadata_from_snapshot("movie",&json!({"keywords":[{"id":42,"name":"space"}],"genres":[],"metadata_coverage":[{"field":"keywords","scope":"movie","fetched_at":stale},{"field":"genres","scope":"movie","fetched_at":stale}]})).unwrap();
    assert_eq!(
        compile_builder("eq('keyword','space')")
            .unwrap()
            .evaluate(&m)
            .truth,
        TruthValue::True
    );
    assert_eq!(
        compile_builder("not eq('keyword','war')")
            .unwrap()
            .evaluate(&m)
            .truth,
        TruthValue::Unknown
    );
    assert_eq!(
        compile_builder("not eq('genre','Horror')")
            .unwrap()
            .evaluate(&m)
            .truth,
        TruthValue::Unknown
    );
}

#[test]
fn reviewed_semantic_choices_need_a_complete_deterministic_branch() {
    let mut logic = DiscoveryPlanLogic {
        result_limit: None,
        deterministic_filters: vec![DiscoveryDeterministicFilter {
            id: "keyword".into(),
            expression: compile_builder("eq('keyword','war')").unwrap(),
        }],
        expression: DiscoveryPlanExpression::All {
            expressions: vec![
                DiscoveryPlanExpression::Not {
                    expression: Box::new(DiscoveryPlanExpression::Filter {
                        id: "keyword".into(),
                    }),
                },
                DiscoveryPlanExpression::Criterion {
                    id: "personal_fit".into(),
                },
            ],
        },
        clause_mappings: vec![],
        classification_disposition: DiscoveryClassificationDisposition::Mixed,
    };
    let mut metadata = movie();
    assert!(!logic.has_supported_deterministic_branch(&metadata));
    metadata.known(QueryField::Keyword, vec![]);
    assert!(logic.has_supported_deterministic_branch(&metadata));
    metadata.known(QueryField::Keyword, vec![QueryValue::Text("war".into())]);
    assert!(!logic.has_supported_deterministic_branch(&metadata));
    logic.expression = DiscoveryPlanExpression::Not {
        expression: Box::new(logic.expression),
    };
    assert!(logic.has_supported_deterministic_branch(&metadata));
    metadata.fields.remove(&QueryField::Keyword);
    assert!(
        logic.has_supported_deterministic_branch(&metadata),
        "negating the whole conjunction leaves a semantic-only OR branch for explicit review"
    );
}

#[test]
fn production_plan_schema_obeys_strict_wire_contract_and_decodes_nulls() {
    use serde_json::{Value, json};
    use std::collections::BTreeSet;
    // Model gateways reject these schema-shape errors before generating output.
    // Validate every definition and nested property, including recursive refs.
    fn inspect(schema: &Value, root: &Value) {
        let object = schema.as_object().expect("schema node is an object");
        for unsupported in ["oneOf", "allOf", "not", "if", "then", "else"] {
            assert!(
                !object.contains_key(unsupported),
                "unsupported {unsupported}"
            );
        }
        if let Some(reference) = object.get("$ref") {
            let path = reference.as_str().unwrap().strip_prefix('#').unwrap();
            assert!(root.pointer(path).is_some(), "dangling schema reference");
        }
        if object.contains_key("enum") || object.contains_key("const") {
            assert!(object.contains_key("type"), "untyped enum/constant");
        }
        if object.get("type") == Some(&json!("object")) {
            assert_eq!(object.get("additionalProperties"), Some(&json!(false)));
            let properties = object["properties"].as_object().unwrap();
            let required: BTreeSet<_> = object["required"]
                .as_array()
                .unwrap()
                .iter()
                .map(|name| name.as_str().unwrap())
                .collect();
            assert_eq!(
                required,
                properties.keys().map(String::as_str).collect()
            );
            for child in properties.values() {
                inspect(child, root);
            }
        }
        if object.get("type") == Some(&json!("array")) {
            inspect(object.get("items").expect("array requires items"), root);
        }
        if let Some(children) = object.get("anyOf") {
            for child in children.as_array().unwrap() {
                inspect(child, root);
            }
        }
        if let Some(definitions) = object.get("$defs") {
            for child in definitions.as_object().unwrap().values() {
                inspect(child, root);
            }
        }
    }
    let schema = query_plan_json_schema();
    assert_eq!(schema["type"], "object");
    assert!(schema.get("anyOf").is_none());
    inspect(&schema, &schema);
    for tool in [compile_builder_tool_schema(), entity_lookup_tool_schema()] {
        inspect(&tool, &tool);
    }
    let id = uuid::Uuid::new_v4();
    let hard = json!({"media_kinds":[],"genres_any":[],"genres_all":[],"min_year":null,"max_year":null,"max_runtime_minutes":null,"exclude_media_ids":[{"Movie":id}],"available_only":true});
    let wire = json!({
        "version":2,"explicit_filters":hard,"hard_filters":hard,
        "semantic_criteria":[],"assumptions":[],"recognized_clauses":[],"conflicts":[],
        "logic":{
            "result_limit":null,"classification_disposition":"deterministic",
            "deterministic_filters":[{"id":"person","expression":{"op":"predicate","predicate":{"op":"credit","credit":{"person_id":7,"kind":"crew","job":"Director","department":null,"scopes":[]}}}}],
            "expression":{"op":"filter","id":"person"},
            "clause_mappings":[{"clause":"Verified director","filter_ids":["person"],"criterion_ids":[]}]
        }
    });
    let decoded: crate::api::types::semantic_discovery::DiscoveryQueryPlan =
        serde_json::from_value(wire).unwrap();
    assert_eq!(
        decoded.hard_filters.exclude_media_ids,
        vec![ferrex_model::MediaID::Movie(ferrex_model::MovieID(id))]
    );
    assert_eq!(decoded.logic.as_ref().unwrap().result_limit, None);
    decoded
        .logic
        .as_ref()
        .unwrap()
        .validate(&decoded.semantic_criteria)
        .unwrap();
}
