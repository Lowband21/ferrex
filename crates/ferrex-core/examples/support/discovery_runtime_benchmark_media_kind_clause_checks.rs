// Actual-manager fresh clause-domain repair. Existing frozen factual fixtures
// and scripted branch controls are reused; no model-quality claim is made.
use super::*;

#[allow(dead_code)]
mod controls {
    // Keep the existing branch-binding witness byte-identical. The nested
    // module reuses its exact fake Research/Jev/selection answers and helpers.
    include!("discovery_runtime_benchmark_branch_binding_checks.rs");
    use ferrex_core::query::expression::{
        CreditCoverage, CreditKind, CreditScope, QueryCredit, QueryExpression,
        QueryField, QueryMetadata, QueryValue, TruthValue,
    };
    use std::collections::BTreeMap;

    struct MediaKindClauseProvider {
        base: BranchRepairProvider,
    }
    impl MediaKindClauseProvider {
        fn bare_director(&self) -> Value {
            // A valid ordinary manually authored AST, with intentionally broad
            // credit scope. Only the mapped fresh "films" clause is invalid.
            json!({"op":"predicate","predicate":{"op":"credit","credit":{"kind":"crew","person_id":self.base.director,"job":"Director","department":null,"scopes":[]}}})
        }
        fn manual_movie_director(&self) -> Value {
            json!({"op":"all","expressions":[{"op":"predicate","predicate":{"op":"equal","field":"media_kind","value":{"type":"text","value":"movie"}}},self.bare_director()]})
        }
        fn plan(&self, packet: &Value, valid: bool) -> Value {
            let mut plan = self.base.plan(packet);
            plan["logic"]["deterministic_filters"][0]["expression"] = if valid {
                self.manual_movie_director()
            } else {
                self.bare_director()
            };
            plan
        }
    }
    #[async_trait]
    impl DiscoveryPipelineProvider for MediaKindClauseProvider {
        async fn chat(
            &self,
            request: DiscoveryChatTurnRequest,
            options: IntelligenceProviderRequestOptions,
        ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
            if request.stage == DiscoveryGenerationStage::Selection {
                return self.base.chat(request, options).await;
            }
            let packet: Value = serde_json::from_str(
                request
                    .messages
                    .iter()
                    .find(|m| m["role"] == "user")
                    .unwrap()["content"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
            let ordinal = self.base.planning.fetch_add(1, Ordering::SeqCst);
            if ordinal >= 5 || request.tools.len() != 6 {
                return failure(
                    "Media-kind repair exceeded existing bounded planning",
                );
            }
            let mut transcript = self.base.transcript.lock().unwrap();
            let schema = request.response_schema.clone().unwrap_or_else(|| {
                // Scripted answer validation is local; tool-active planning has no
                // final provider response format on the untouched request.
                assert_eq!(request.stage, DiscoveryGenerationStage::Planning);
                assert!(!request.tools.is_empty());
                ferrex_core::query::discovery_logic::query_plan_json_schema()
            });
            if let Some(initial) = &transcript.initial_packet {
                if initial != &packet
                    || transcript.initial_schema.as_ref() != Some(&schema)
                {
                    return failure(
                        "Media-kind repair changed immutable packet or schema",
                    );
                }
            } else {
                if packet["immutable_explicit_filters"]["media_kinds"]
                    != json!([])
                {
                    return failure(
                        "Media-kind fixture accidentally imposed a global Movie gate",
                    );
                }
                transcript.initial_packet = Some(packet.clone());
                transcript.initial_schema = Some(schema);
            }
            match ordinal {
                0 => tool_reply(vec![
                    tool(
                        "kind-director-lookup",
                        "entity_lookup",
                        json!({"kind":"person","name":"Christopher Nolan"}),
                    ),
                    tool(
                        "kind-actor-lookup",
                        "entity_lookup",
                        json!({"kind":"person","name":"Adam Sandler"}),
                    ),
                ]),
                1 => {
                    for (id, person) in [
                        ("kind-director-lookup", self.base.director),
                        ("kind-actor-lookup", self.base.actor),
                    ] {
                        if !result(&request.messages, id)["entities"]
                            .as_array()
                            .is_some_and(|entities| {
                                entities.iter().any(|e| {
                                    e["kind"] == "person"
                                        && e["id"].as_i64() == Some(person)
                                })
                            })
                        {
                            return failure(
                                "Media-kind repair lost exact authorized person resolution",
                            );
                        }
                    }
                    tool_reply(vec![
                        tool(
                            "kind-bare-compile",
                            "compile_query",
                            json!({"builder":format!("credit(person={},kind='crew',job='Director')",self.base.director)}),
                        ),
                        tool(
                            "kind-movie-compile",
                            "compile_query",
                            json!({"builder":format!("eq('media_kind','movie') and credit(person={},kind='crew',job='Director')",self.base.director)}),
                        ),
                        tool(
                            "kind-actor-compile",
                            "compile_query",
                            json!({"builder":format!("credit(person={},kind='cast')",self.base.actor)}),
                        ),
                    ])
                }
                2 => {
                    for (id, expression) in [
                        ("kind-bare-compile", self.bare_director()),
                        ("kind-movie-compile", self.manual_movie_director()),
                        ("kind-actor-compile", self.base.expression("actor")),
                    ] {
                        let compiled = result(&request.messages, id);
                        if compiled["validated"] != true
                            || compiled["expression"] != expression
                        {
                            return failure(
                                "Media-kind repair did not compile each exact independent AST",
                            );
                        }
                    }
                    // Typed manual expressions remain legal at the ordinary
                    // preview seam, including the broad crew credit itself.
                    tool_reply(vec![
                        tool(
                            "kind-bare-preview",
                            "expression_preview",
                            json!({"expression":self.bare_director()}),
                        ),
                        tool(
                            "kind-movie-preview",
                            "expression_preview",
                            json!({"expression":self.manual_movie_director()}),
                        ),
                        tool(
                            "kind-actor-preview",
                            "expression_preview",
                            json!({"expression":self.base.expression("actor")}),
                        ),
                    ])
                }
                3 => {
                    for (id, expression, count) in [
                        ("kind-bare-preview", self.bare_director(), 2),
                        ("kind-movie-preview", self.manual_movie_director(), 2),
                        (
                            "kind-actor-preview",
                            self.base.expression("actor"),
                            10,
                        ),
                    ] {
                        let preview = result(&request.messages, id);
                        if preview["complete"] != true
                            || preview["matched"] != count
                            || preview["unknown"] != 0
                            || preview["expression"] != expression
                        {
                            return failure(
                                "Media-kind repair changed exact authorized branch preview membership",
                            );
                        }
                        transcript.previews.push(preview);
                    }
                    final_reply(self.plan(&packet, false), &request)
                }
                4 => {
                    let text = request
                        .messages
                        .last()
                        .filter(|m| m["role"] == "user")
                        .and_then(|m| m["content"].as_str())
                        .unwrap();
                    if !text.starts_with("Repair the query plan using the validation report below.") {
                        return failure("Mapped films branch was accepted without its Movie predicate");
                    }
                    let report: Value = serde_json::Deserializer::from_str(
                        &text[text.find('{').unwrap()..],
                    )
                    .into_iter::<Value>()
                    .next()
                    .unwrap()
                    .unwrap();
                    let message = report["error"]
                        .as_str()
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    if report["category"] != "query_plan_validation"
                        || report["attempt"] != 1
                        // Complete accepted expressions have no unbound
                        // report: production intentionally omits this field.
                        || report.get("expression_bindings").is_some()
                        || !message.contains("explicit media-kind clause")
                        || !message.contains("movie")
                        || !message.contains("nolan films")
                        || !message.contains("director-films")
                    {
                        let bounded_report: String =
                            report.to_string().chars().take(2048).collect();
                        return failure(&format!(
                            "Media-kind clause feedback did not isolate the mapped Movie requirement from already-bound expressions: {bounded_report}",
                        ));
                    }
                    transcript.repair = Some(report);
                    // Both complete alternatives were already compiled and
                    // previewed independently; no binding waiver or extra tool
                    // dispatch is needed for the bounded domain repair.
                    final_reply(self.plan(&packet, true), &request)
                }
                _ => unreachable!(),
            }
        }
        async fn research(
            &self,
            request: DiscoveryResearchRequest,
            options: IntelligenceProviderRequestOptions,
        ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
            self.base.research(request, options).await
        }
        async fn classify(
            &self,
            request: DiscoveryClassificationRequest,
            options: IntelligenceProviderRequestOptions,
        ) -> IntelligenceProviderResult<DiscoveryClassificationResponse>
        {
            self.base.classify(request, options).await
        }
    }

    fn domain_probes(
        good: &DiscoveryQueryPlan,
        bad: &DiscoveryQueryPlan,
        director: i64,
        actor: i64,
    ) -> Result<Value> {
        let credit = |person, kind, scope| QueryCredit {
            person_id: person,
            name: "Scripted domain witness".into(),
            kind,
            job: if kind == CreditKind::Crew {
                Some("Director".into())
            } else {
                None
            },
            department: if kind == CreditKind::Crew {
                Some("Directing".into())
            } else {
                None
            },
            character: None,
            scope,
            credit_id: None,
            episode_id: None,
            order: None,
            episode_count: None,
            total_episode_count: None,
        };
        let mut series = QueryMetadata::default();
        series.known(
            QueryField::MediaKind,
            vec![QueryValue::Text("series".into())],
        );
        for kind in [CreditKind::Cast, CreditKind::Crew] {
            for scope in [
                CreditScope::Movie,
                CreditScope::SeriesAggregate,
                CreditScope::Episode,
                CreditScope::GuestStar,
            ] {
                series
                    .complete_credit_scopes
                    .insert(CreditCoverage { kind, scope });
            }
        }
        series.credits.push(credit(
            director,
            CreditKind::Crew,
            CreditScope::SeriesAggregate,
        ));
        let answers = BTreeMap::new();
        let bad_result =
            bad.logic.as_ref().unwrap().evaluate(&series, &answers);
        let good_result =
            good.logic.as_ref().unwrap().evaluate(&series, &answers);
        if bad_result.truth != TruthValue::True
            || !bad_result.deterministic_match
            || good_result.truth != TruthValue::False
            || good_result.deterministic_match
        {
            return Err("Movie clause repair did not reject the actual director-only Series domain witness".into());
        }
        let mut actor_series = series.clone();
        actor_series.credits =
            vec![credit(actor, CreditKind::Cast, CreditScope::GuestStar)];
        let pending = good
            .logic
            .as_ref()
            .unwrap()
            .evaluate(&actor_series, &answers);
        let mut supported = BTreeMap::new();
        supported.insert("serious-role".into(), TruthValue::True);
        let accepted = good
            .logic
            .as_ref()
            .unwrap()
            .evaluate(&actor_series, &supported);
        if pending.truth != TruthValue::Unknown
            || pending.deterministic_match
            || pending.pending_criteria
                != BTreeSet::from(["serious-role".into()])
            || accepted.truth != TruthValue::True
            || accepted.deterministic_match
        {
            return Err("Movie branch gate leaked into the broad actor-Series semantic branch".into());
        }
        Ok(
            json!({"scripted_domain_metadata":true,"series_db_ingestion_claim":false,"director_only_series":{"before":"true_deterministic","after":"false"},"actor_guest_series":{"without_semantic_answer":"unknown","pending_criteria":pending.pending_criteria,"with_supported_semantic_answer":"true","deterministic_match":false},"witnesses":{"director_only_series":series,"actor_guest_series":actor_series}}),
        )
    }

    pub(super) async fn run_kind(
        pool: &PgPool,
        facts: &Facts,
        receipts: &Receipts,
        profile: DiscoveryPipelineProfile,
        facts_hash: &str,
    ) -> Result<()> {
        let director = facts
            .movies
            .iter()
            .flat_map(|m| m.crew.iter())
            .find(|c| c["name"] == "Christopher Nolan")
            .and_then(|c| c["id"].as_i64())
            .ok_or("Media-kind fixture needs authorized Nolan credit")?;
        let actor = facts
            .movies
            .iter()
            .flat_map(|m| m.cast.iter())
            .find(|c| c["name"] == "Adam Sandler")
            .and_then(|c| c["id"].as_i64())
            .ok_or("Media-kind fixture needs authorized Sandler credit")?;
        let mut case = facts
            .cases
            .iter()
            .find(|c| c.id == "era_exact")
            .ok_or("Media-kind fixture needs frozen Movie facts")?
            .clone();
        case.id = "fresh_mapped_media_kind_clause_repair".into();
        case.prompt = "Nolan films OR serious Adam Sandler roles".into();
        let id = |tmdb_id| {
            MediaID::Movie(MovieID(stable_id(&format!(
                "benchmark-{}-movie-{tmdb_id}",
                case.id
            ))))
        };
        let semantic: HashSet<_> = facts
            .movies
            .iter()
            .filter(|m| m.cast.iter().any(|c| c["id"].as_i64() == Some(actor)))
            .map(|m| id(m.tmdb_id))
            .collect();
        let deterministic: HashSet<_> = facts
            .movies
            .iter()
            .filter(|m| {
                m.crew.iter().any(|c| {
                    c["id"].as_i64() == Some(director) && c["job"] == "Director"
                })
            })
            .map(|m| id(m.tmdb_id))
            .collect();
        if semantic.len() != 10
            || deterministic.len() != 2
            || !semantic.is_disjoint(&deterministic)
        {
            return Err("Media-kind factual branch memberships changed".into());
        }
        let expected: HashSet<_> =
            semantic.union(&deterministic).copied().collect();
        let identities: HashSet<_> = semantic
            .iter()
            .map(|id| serde_json::to_string(id).unwrap())
            .collect();
        let (corpus, access, library) = seed(pool, facts, &case).await?;
        let provider = Arc::new(MediaKindClauseProvider {
            base: BranchRepairProvider {
                director,
                actor,
                semantic_identities: identities.clone(),
                planning: AtomicUsize::new(0),
                selection: AtomicUsize::new(0),
                transcript: Mutex::new(Transcript::default()),
            },
        });
        let repository =
            Arc::new(SemanticDiscoveryRepository::new(pool.clone()));
        let runtime = IntelligenceRunManager::from_repositories(
            IntelligenceRunManagerConfig {
                enabled: true,
                provider_name: "openrouter".into(),
                default_model: Some(SUPER_MODEL.into()),
                ..Default::default()
            },
            Arc::new(PostgresIntelligenceRepository::new(pool.clone())),
            Arc::new(PostgresQueryRepository::new(pool.clone())),
            Arc::new(NoIncumbent),
        )
        .with_discovery_pipeline_provider(provider.clone());
        let request = DiscoveryRequest {
            request_id: Uuid::new_v4(),
            pipeline: DiscoveryPipelineOptions {
                planner_profile: profile,
                selector_profile: profile,
                classifier_enabled: true,
                max_evaluated_candidates: 64,
            },
            prompt: case.prompt,
            library_ids: vec![library],
            filters: HardFilters::default(),
            reference_media_ids: vec![],
            pinned_media_ids: vec![],
            target_count: 16,
            use_watch_history: false,
            language: None,
        };
        let prepared = runtime
            .prepare_discovery(
                corpus.clone(),
                request,
                repository.clone(),
                access,
                None,
                false,
            )
            .await?;
        let proposal = runtime.execute_discovery(prepared).await?;
        let transcript = provider.base.transcript.lock().unwrap();
        if provider.base.planning.load(Ordering::SeqCst) != 5
            || transcript.previews.len() != 3
            || transcript.repair.is_none()
            || transcript.research_identities.len() != 10
            || transcript.classification_identities.len() != 10
            || transcript
                .research_identities
                .iter()
                .cloned()
                .collect::<HashSet<_>>()
                != identities
            || transcript
                .classification_identities
                .iter()
                .cloned()
                .collect::<HashSet<_>>()
                != identities
        {
            return Err("Media-kind repair lost bounded stage counts, actor coverage or director bypass".into());
        }
        let packet = transcript.initial_packet.clone().unwrap();
        let repair = transcript.repair.clone().unwrap();
        let previews = transcript.previews.clone();
        let research_ids = transcript.research_identities.clone();
        let classification_ids = transcript.classification_identities.clone();
        drop(transcript);
        let plan = proposal
            .query_plan
            .as_ref()
            .ok_or("Media-kind repair lost persisted plan")?;
        let good: DiscoveryQueryPlan =
            serde_json::from_value(provider.plan(&packet, true))?;
        let bad: DiscoveryQueryPlan =
            serde_json::from_value(provider.plan(&packet, false))?;
        if serde_json::to_value(&plan.logic)?
            != serde_json::to_value(&good.logic)?
            || !plan.hard_filters.media_kinds.is_empty()
        {
            return Err("Media-kind repair altered full branch logic or imposed a global kind gate".into());
        }
        let bare: QueryExpression =
            serde_json::from_value(provider.bare_director())?;
        bare.validate()?;
        let probes = domain_probes(plan, &bad, director, actor)?;
        let chosen: Vec<_> =
            proposal.choices.iter().map(|c| c.media_id).collect();
        if chosen.len() != 12
            || chosen.iter().copied().collect::<HashSet<_>>() != expected
            || !proposal
                .evaluation
                .as_ref()
                .is_some_and(|e| e.complete && e.classified_count == 10)
        {
            return Err("Media-kind repair changed exact accepted Movie membership or semantic coverage".into());
        }
        let considered = repository
            .considered_page(
                &corpus,
                proposal.id,
                DiscoveryConsideredPageRequest {
                    cursor: None,
                    page_size: 32,
                    sort: DiscoveryConsideredSort::Relevance,
                },
            )
            .await?;
        if considered.total != 12
            || considered.items.iter().any(|c| {
                deterministic.contains(&c.media_id)
                    && (!c.deterministic_match
                        || c.classified
                        || c.judgment.is_some())
            })
            || considered.items.iter().any(|c| {
                semantic.contains(&c.media_id)
                    && (c.deterministic_match || !c.classified)
            })
        {
            return Err("Media-kind repair lost deterministic versus semantic manager witnesses".into());
        }
        let operation = repository
            .operation_for_proposal(&corpus, proposal.id)
            .await?;
        let saved = LiveCollectionRepository::new(pool.clone())
            .create_from_proposal(
                &corpus,
                CreateLiveCollectionFromProposalRequest {
                    request_id: Uuid::new_v4(),
                    authority: operation.authority,
                    proposal_id: proposal.id,
                    proposal_revision: operation.proposal_revision.unwrap(),
                    evidence_revision: proposal
                        .evaluation
                        .as_ref()
                        .map(|e| e.revision.clone()),
                    reviewed_media_ids: chosen.clone(),
                    rule: operation.rule,
                    title: "Scripted mapped Movie-clause exact Save".into(),
                    refresh_interval_minutes: 60,
                    automatic: false,
                    pinned_media_ids: vec![],
                    excluded_media_ids: vec![],
                },
            )
            .await?;
        if saved.members != chosen {
            return Err(
                "Media-kind repair Save changed exact reviewed membership"
                    .into(),
            );
        }
        receipts.write(json!({"type":"scripted_media_kind_clause_check","scenario":"bound_bare_films_branch_rejected_then_movie_gated_repair","scripted":true,"paid_dispatch":false,"quality_measured":false,"facts_sha256":facts_hash,"planning_calls":5,"entity_lookup_calls":2,"compile_query_calls":3,"expression_preview_calls":3,"parallel_compile_calls":3,"parallel_typed_preview_calls":3,"bounded_repair_count":1,"final_answer_calls":2,"ordinary_manual_ast_valid":true,"both_director_alternatives_independently_bound_before_invalid_final":true,"validation_feedback":[repair],"research_calls":research_ids.len(),"classification_calls":classification_ids.len(),"research_identities":research_ids,"classification_identities":classification_ids,"deterministic_branch_media_ids":deterministic,"semantic_branch_media_ids":semantic,"selection_calls":provider.base.selection.load(Ordering::SeqCst),"preview_results":previews,"full_plan_domain_probes":probes,"matched_count":chosen.len(),"proposal":proposal,"considered":considered,"save_receipt":saved,"boundary":"Factual controlled Movie cast/crew memberships and actual manager repair are asserted. Series/Guest metadata probes exercise the shared typed evaluator without claiming Series ingestion. Semantic answers/reasons are scripted instrumentation; no facts/gold or model-quality gate changes."}))?;
        Ok(())
    }
}

pub(super) async fn run(
    pool: &PgPool,
    facts: &Facts,
    receipts: &Receipts,
    profile: DiscoveryPipelineProfile,
    facts_hash: &str,
) -> Result<()> {
    controls::run_kind(pool, facts, receipts, profile, facts_hash).await
}
