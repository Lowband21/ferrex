//! Search context is a bounded projection, never a replacement for the catalog
//! evidence used by Jev or the full-metadata research/judgment cache hashes.
use super::*;
use crate::query::expression::CreditPredicate;

fn predicates(expression: &QueryExpression, out: &mut Vec<CreditPredicate>) {
    match expression {
        QueryExpression::All { expressions } => {
            for e in expressions {
                predicates(e, out);
            }
        }
        // Alternatives and negations do not establish a required positive role.
        QueryExpression::Any { .. } | QueryExpression::Not { .. } => {}
        QueryExpression::Predicate {
            predicate: QueryPredicate::Credit { credit },
        } => {
            if !out.contains(credit) {
                out.push(credit.clone());
            }
        }
        _ => {}
    }
}
fn required_filters<'a>(
    expression: &'a crate::query::discovery_logic::DiscoveryPlanExpression,
    out: &mut Vec<&'a str>,
) {
    use crate::query::discovery_logic::DiscoveryPlanExpression as E;
    match expression {
        E::All { expressions } => {
            for e in expressions {
                required_filters(e, out);
            }
        }
        E::Filter { id } => out.push(id),
        _ => {}
    }
}
fn credit_context(
    plan: &DiscoveryQueryPlan,
    metadata: Option<&QueryMetadata>,
) -> Vec<Value> {
    let Some(metadata) = metadata else {
        return vec![];
    };
    let mut contexts = vec![];
    let mut required = vec![];
    if let Some(logic) = &plan.logic {
        required_filters(&logic.expression, &mut required);
    }
    for filter in plan
        .logic
        .iter()
        .flat_map(|l| &l.deterministic_filters)
        .filter(|f| required.contains(&f.id.as_str()))
    {
        let mut requested = vec![];
        predicates(&filter.expression, &mut requested);
        for predicate in requested {
            let expression = QueryExpression::Predicate {
                predicate: QueryPredicate::Credit {
                    credit: predicate.clone(),
                },
            };
            // Reuse the executable same-record role/scope semantics, including
            // media-kind compatibility. A single-record positive probe cannot
            // accidentally use coverage to prove absence.
            let mut probe = QueryMetadata::default();
            if let Some(kind) = metadata.fields.get(&QueryField::MediaKind) {
                probe.fields.insert(QueryField::MediaKind, kind.clone());
            }
            let mut groups = BTreeMap::<String, Value>::new();
            for credit in metadata.credits.iter().filter(|c| {
                c.person_id == predicate.person_id && c.kind == predicate.kind
            }) {
                probe.credits = vec![credit.clone()];
                if expression.evaluate(&probe).truth != TruthValue::True {
                    continue;
                }
                // Keep distinct applicable role facts, not catalog record IDs or
                // repeated per-episode occurrences. Full scope coverage stays local.
                let mut role = json!({"name":credit.name,"kind":credit.kind,"scope":credit.scope});
                for (key, value) in [
                    ("job", &credit.job),
                    ("department", &credit.department),
                    ("character", &credit.character),
                ] {
                    if let Some(value) = value {
                        role[key] = json!(value);
                    }
                }
                groups.insert(
                    serde_json::to_string(&role).expect("JSON role"),
                    role,
                );
            }
            let context = json!({"required_role":predicate,"roles":groups.into_values().collect::<Vec<_>>()});
            if !contexts.contains(&context) {
                contexts.push(context);
            }
        }
    }
    contexts
}

pub(super) fn build(
    plan: &DiscoveryQueryPlan,
    targets: &[MediaID],
    evidence: &[CorpusWindowItem],
) -> Result<(String, Vec<String>)> {
    let mut facts = vec![];
    let mut queries = vec![];
    for target in targets {
        let item = evidence
            .iter()
            .find(|e| e.evidence.metadata.media_id == *target)
            .ok_or_else(|| invalid("Exact research target missing"))?;
        let row = &item.evidence.metadata;
        let kind = match row.media_id {
            MediaID::Movie(_) => "movie",
            MediaID::Series(_) => "series",
            MediaID::Season(_) => "season",
            MediaID::Episode(_) => "episode",
        };
        let tmdb = item
            .tmdb_id
            .map(|id| format!(" TMDB {id}"))
            .unwrap_or_default();
        let mut query = format!(
            "{} {} {kind}{tmdb}",
            row.title,
            row.year.map(|y| y.to_string()).unwrap_or_default()
        );
        if query.chars().count() > 200 {
            if let Some(id) = item.tmdb_id {
                query = format!("TMDB {kind} {id}");
            }
        }
        if queries.len() < 3 && !queries.contains(&query) {
            queries.push(query);
        }
        // Keep the exact identity query. For a single title add a topical
        // query in the same request, using only evidence already included in
        // the objective. Leave all three slots for multi-work disambiguation.
        if targets.len() == 1
            && let Some(year) = row.year
            && let Some(clue) = plan
                .semantic_criteria
                .iter()
                .filter_map(|c| c.research_recipe.as_ref())
                .flat_map(|r| &r.required_evidence)
                .map(|v| v.trim())
                .find(|v| !v.is_empty() && v.chars().count() <= 100)
        {
            let topical = format!("{} {year} {kind} {clue}", row.title);
            if topical.chars().count() <= 200 && !queries.contains(&topical) {
                queries.push(topical);
            }
        }
        let metadata = item
            .evidence
            .details
            .as_ref()
            .and_then(|d| d.structured_metadata.as_ref());
        facts.push(json!({"work":{"tmdb":item.tmdb_id,"kind":kind,"title":row.title,"year":row.year},"roles":credit_context(plan,metadata)}));
    }
    let recipes:Vec<_>=plan.semantic_criteria.iter().map(|c| {
        let mut questions=vec![c.question.clone()];
        let mut scopes=vec![c.scope.clone()];
        let mut required=vec![];
        if let Some(recipe)=&c.research_recipe {
            if !questions.contains(&recipe.question) { questions.push(recipe.question.clone()); }
            if !scopes.contains(&recipe.scope) { scopes.push(recipe.scope.clone()); }
            required=recipe.required_evidence.clone();
        }
        json!({"questions":questions,"scope":scopes,"required_evidence":required})
    }).collect();
    let objective = serde_json::to_string(
        &json!({"works":facts,"research":recipes,
        "instruction":"Find evidence for and against these questions. Keep claims bound to each exact work and role; missing catalog roles do not prove absence."}),
    )?;
    crate::infra::parallel::validate_search_input(&objective, &queries)
        .map_err(|error| invalid(error.to_string()))?;
    Ok((objective, queries))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::query::expression::{CreditScope, QueryCredit, QueryValue};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    pub(crate) fn large_series() -> (DiscoveryQueryPlan, CorpusWindowItem) {
        let (mut plan, mut candidate) =
            super::super::tests::routing_fixture(true, 0.8, 0.9);
        candidate.evidence.metadata.media_id =
            MediaID::Series(ferrex_model::SeriesID(Uuid::from_u128(43)));
        plan.semantic_criteria[0].required_fields =
            vec![QueryField::Cast, QueryField::Crew];
        plan.logic.as_mut().unwrap().deterministic_filters = vec![
            crate::query::discovery_logic::DiscoveryDeterministicFilter {
                id: "actor".into(),
                expression: QueryExpression::Predicate {
                    predicate: QueryPredicate::Credit {
                        credit: CreditPredicate {
                            person_id: 42,
                            kind: CreditKind::Cast,
                            job: None,
                            department: None,
                            scopes: vec![CreditScope::GuestStar],
                        },
                    },
                },
            },
        ];
        plan.logic.as_mut().unwrap().expression=serde_json::from_value(json!({"op":"all","expressions":[{"op":"filter","id":"actor"},{"op":"criterion","id":"quality"}]})).unwrap();
        let mut metadata = QueryMetadata::default();
        metadata.known(
            QueryField::MediaKind,
            vec![QueryValue::Text("series".into())],
        );
        for i in 0..3000 {
            metadata.credits.push(QueryCredit {
                person_id: if i < 400 { 42 } else { 1000 + i },
                name: if i < 400 {
                    "Requested Actor".into()
                } else {
                    format!("Unrelated detailed cast or crew person {i}")
                },
                order: Some(i as u32),
                episode_count: None,
                total_episode_count: Some(500),
                kind: if i % 2 == 0 || i < 400 {
                    CreditKind::Cast
                } else {
                    CreditKind::Crew
                },
                job: None,
                department: None,
                character: Some(if i < 400 {
                    "Dramatic witness".into()
                } else {
                    "Unrelated role".into()
                }),
                scope: CreditScope::GuestStar,
                credit_id: Some(format!("catalog-credit-{i}")),
                episode_id: Some(Uuid::from_u128(100 + i as u128)),
            });
        }
        let mut wrong = metadata.credits[0].clone();
        wrong.scope = CreditScope::SeriesAggregate;
        wrong.character = Some("WRONG_SCOPE".into());
        metadata.credits.push(wrong);
        let mut wrong = metadata.credits[0].clone();
        wrong.kind = CreditKind::Crew;
        wrong.character = Some("WRONG_KIND".into());
        metadata.credits.push(wrong);
        candidate
            .evidence
            .details
            .as_mut()
            .unwrap()
            .structured_metadata = Some(metadata);
        (
            plan,
            CorpusWindowItem {
                key: ("series".into(), Uuid::from_u128(43)),
                tmdb_id: Some(123456),
                evidence: candidate.evidence,
            },
        )
    }

    #[tokio::test]
    async fn large_catalog_research_objective_is_compact_exact_and_reaches_real_adapter()
     {
        let (plan, item) = large_series();
        let before = canonical_hash(&item.evidence).unwrap();
        let query_hash = research_query_hash(&plan, &item.evidence).unwrap();
        let mut changed = item.evidence.clone();
        changed
            .details
            .as_mut()
            .unwrap()
            .structured_metadata
            .as_mut()
            .unwrap()
            .credits[2000]
            .name
            .push_str(" corrected");
        assert_ne!(
            query_hash,
            research_query_hash(&plan, &changed).unwrap(),
            "full catalog still invalidates research bindings"
        );
        let catalog_size = serde_json::to_vec(&item.evidence).unwrap().len();
        assert!(catalog_size > 600_000);
        let (objective, queries) = build(
            &plan,
            &[item.evidence.metadata.media_id],
            std::slice::from_ref(&item),
        )
        .unwrap();
        assert!(objective.len() < 2000, "{} bytes", objective.len());
        assert!(
            !objective.contains("WRONG_")
                && !objective.contains("Unrelated")
                && !objective.contains("metadata_hash")
                && !objective.contains("media_id")
        );
        let value: Value = serde_json::from_str(&objective).unwrap();
        assert_eq!(
            value["works"][0]["work"],
            json!({"tmdb":123456,"kind":"series","title":"Exact Work","year":2024})
        );
        assert_eq!(
            value["works"][0]["roles"][0]["roles"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            value["works"][0]["roles"][0]["roles"][0]["scope"],
            "guest_star"
        );
        assert_eq!(canonical_hash(&item.evidence).unwrap(), before);
        let packet = evidence_packet_for_plan(&item.evidence, &plan);
        let projected = &packet["details"]["structured_metadata"];
        assert_eq!(
            projected["cast"]["rows"].as_array().unwrap().len()
                + projected["crew"]["rows"].as_array().unwrap().len(),
            3002
        );
        eprintln!(
            "research objective fixture: catalog={catalog_size} bytes; objective={} bytes/{} characters; query={} bytes",
            objective.len(),
            objective.chars().count(),
            queries[0].len()
        );
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint =
            format!("http://{}/v1/search", listener.local_addr().unwrap());
        let expected = objective.clone();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = vec![];
            let body = loop {
                let mut chunk = [0u8; 4096];
                let n = socket.read(&mut chunk).await.unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
                if let Some(split) =
                    bytes.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    let headers = String::from_utf8_lossy(&bytes[..split]);
                    let len: usize = headers
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|s| s.trim().parse().unwrap())
                        })
                        .unwrap();
                    if bytes.len() >= split + 4 + len {
                        break serde_json::from_slice::<Value>(
                            &bytes[split + 4..split + 4 + len],
                        )
                        .unwrap();
                    }
                }
            };
            assert_eq!(body["objective"], expected);
            assert_eq!(
                body["search_queries"],
                json!([
                    "Exact Work 2024 series TMDB 123456",
                    "Exact Work 2024 series substantial performance rather than cameo"
                ])
            );
            assert_eq!(body["mode"], "turbo");
            assert_eq!(body["max_chars_total"], 8000);
            let response=json!({"search_id":"fixture","results":[{"url":"https://example.test/exact","excerpts":["Evidence about the exact role"]}],"usage":[{"name":"sku_search","count":1}]}).to_string();
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",response.len(),response).as_bytes()).await.unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        let binding =
            canonical_hash(&(item.evidence.metadata.media_id, &plan)).unwrap();
        let response=crate::infra::parallel::loopback_search(DiscoveryResearchRequest {
            identity:serde_json::to_string(&item.evidence.metadata.media_id).unwrap(),evidence_hash:before,criteria:criteria(&plan),
            state:json!({"operation_id":Uuid::now_v7(),"binding_hash":binding,"objective":objective,"search_queries":queries})
        },endpoint,dir.path().join("budget.json")).await.unwrap();
        server.await.unwrap();
        assert_eq!(response.sources.len(), 1);
        assert!(!response.cached);
        let ledger: Value = serde_json::from_slice(
            &std::fs::read(dir.path().join("budget.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(ledger["attempts"].as_object().unwrap().len(), 1);
    }

    #[test]
    fn shared_research_objective_keeps_distinct_work_roles_and_rejects_unbounded_meaning()
     {
        let (mut plan, first) = large_series();
        let mut second = first.clone();
        second.evidence.metadata.media_id =
            MediaID::Series(ferrex_model::SeriesID(Uuid::from_u128(44)));
        second.tmdb_id = Some(654321);
        second.evidence.metadata.title = "Other Work".into();
        for credit in &mut second
            .evidence
            .details
            .as_mut()
            .unwrap()
            .structured_metadata
            .as_mut()
            .unwrap()
            .credits
        {
            if credit.person_id == 42 {
                credit.character = Some("Different character".into());
            }
        }
        let targets = [
            first.evidence.metadata.media_id,
            second.evidence.metadata.media_id,
        ];
        let (objective, _) =
            build(&plan, &targets, &[first.clone(), second]).unwrap();
        let value: Value = serde_json::from_str(&objective).unwrap();
        assert_eq!(value["works"][1]["work"]["tmdb"], 654321);
        assert_eq!(
            value["works"][0]["roles"][0]["roles"][0]["character"],
            "Dramatic witness"
        );
        assert_eq!(
            value["works"][1]["roles"][0]["roles"][0]["character"],
            "Different character"
        );
        plan.semantic_criteria[0]
            .research_recipe
            .as_mut()
            .unwrap()
            .required_evidence = vec![
            "Must preserve this specific evidence requirement. ".repeat(120),
        ];
        assert!(build(&plan, &targets[..1], &[first]).is_err());
    }
    #[test]
    fn negative_and_alternative_filters_never_become_required_positive_roles() {
        let (plan, item) = large_series();
        for op in ["not", "any"] {
            let mut altered = plan.clone();
            let filter =
                &mut altered.logic.as_mut().unwrap().deterministic_filters[0];
            let expression = filter.expression.clone();
            filter.expression = if op == "not" {
                QueryExpression::Not {
                    expression: Box::new(expression),
                }
            } else {
                QueryExpression::Any {
                    expressions: vec![expression],
                }
            };
            let (objective, _) = build(
                &altered,
                &[item.evidence.metadata.media_id],
                std::slice::from_ref(&item),
            )
            .unwrap();
            let value: Value = serde_json::from_str(&objective).unwrap();
            assert_eq!(value["works"][0]["roles"], json!([]));
        }
        for expression in [
            json!({"op":"any","expressions":[{"op":"filter","id":"actor"},{"op":"criterion","id":"quality"}]}),
            json!({"op":"not","expression":{"op":"filter","id":"actor"}}),
            json!({"op":"criterion","id":"quality"}),
        ] {
            let mut altered = plan.clone();
            altered.logic.as_mut().unwrap().expression =
                serde_json::from_value(expression).unwrap();
            let (objective, _) = build(
                &altered,
                &[item.evidence.metadata.media_id],
                std::slice::from_ref(&item),
            )
            .unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&objective).unwrap()["works"][0]
                    ["roles"],
                json!([])
            );
        }
    }
}
