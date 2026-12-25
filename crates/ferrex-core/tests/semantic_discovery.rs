//! No hosted calls: fixture corpus, scripted provider and durable reservations.
#![recursion_limit = "256"]

use async_trait::async_trait;
use ferrex_core::{
    api::types::{
        intelligence::{
            IntelligenceModelStatus, IntelligenceProviderStatus,
            IntelligenceRunCancelRequest,
        },
        lab::{HardFilters, ProposalStatus},
        semantic_discovery::*,
    },
    application::{
        discovery_refinement::DiscoveryRuleRequest,
        intelligence_runtime::{
            IntelligenceRunManager, IntelligenceRunManagerConfig,
        },
    },
    database::{
        repositories::{
            content_access::PostgresContentAccessRepository,
            intelligence::PostgresIntelligenceRepository,
            query::PostgresQueryRepository,
            semantic_discovery::SemanticDiscoveryRepository,
        },
        repository_ports::content_access::ContentAccessRepository,
    },
    domain::{content_access::AuthorizedCorpus, intelligence::*},
};
use ferrex_model::{LibraryId, MediaID, MovieID};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex, atomic::Ordering},
    time::Duration,
};
use tokio::sync::Notify;
use uuid::Uuid;

#[cfg(feature = "discovery-diagnostics")]
#[path = "semantic_discovery/diagnostic_export.rs"]
mod diagnostic_export;

#[path = "semantic_discovery/evidence_routing.rs"]
mod evidence_routing;

#[path = "semantic_discovery/retained_refinement.rs"]
mod retained_refinement;

#[path = "semantic_discovery/query_expression.rs"]
mod query_expression;

#[path = "semantic_discovery/guest_projection.rs"]
mod guest_projection;

#[path = "semantic_discovery/reviewed_packets.rs"]
mod reviewed_packets;

#[path = "semantic_discovery/reliability_pipeline.rs"]
mod reliability_pipeline;

#[path = "semantic_discovery/output_recovery.rs"]
mod output_recovery;

#[path = "semantic_discovery/planner_protocol.rs"]
mod planner_protocol;

#[path = "semantic_discovery/identity_selection.rs"]
mod identity_selection;

#[path = "semantic_discovery/typed_scripted_provider.rs"]
mod typed_scripted_provider;

#[cfg(unix)]
#[path = "semantic_discovery/live_qwen.rs"]
mod live_qwen;

#[path = "semantic_discovery/luna_only.rs"]
mod hosted_only;

#[path = "semantic_discovery/required_pipeline.rs"]
mod required_pipeline;

#[path = "semantic_discovery/plan_edit.rs"]
mod plan_edit;

#[path = "semantic_discovery/runtime_progress.rs"]
mod runtime_progress;

#[derive(Clone)]
enum Step {
    Plan,
    MediaIntent(Value),
    OversizedResearchPlan,
    AnimationPlan,
    BadPlan,
    Pick,
    PickTitles(Vec<String>),
    PickAll,
    PickNone,
    BadCitations,
    BadCitationsWrongIdentity,
    BadPick,
    WrongIdentity,
    MixedIdentity,
    PickSecond,
    Pending,
    Unavailable,
}
struct ScriptedProvider {
    direct: bool,
    research_limit: std::sync::atomic::AtomicUsize,
    research_actions: Mutex<HashMap<MediaID, &'static str>>,
    model: String,
    provider: String,
    steps: Mutex<VecDeque<Step>>,
    calls: Mutex<Vec<IntelligenceChatCompletionRequest>>,
    typed_calls:
        Mutex<Vec<ferrex_core::infra::intelligence::DiscoveryChatTurnRequest>>,
    classifications: std::sync::atomic::AtomicUsize,
    candidate_window: std::sync::atomic::AtomicUsize,
    researches: std::sync::atomic::AtomicUsize,
    rolling_probe: std::sync::atomic::AtomicBool,
    rolling_gate: Notify,
    classification_context_rejections: Mutex<HashSet<MediaID>>,
    classification_identities: Mutex<Vec<MediaID>>,
    classification_state_bytes: Mutex<Vec<usize>>,
    classification_overrides:
        Mutex<HashMap<MediaID, typed_scripted_provider::ScriptedJudgment>>,
    dispatched: Notify,
    revoke_on_bad_pick: Mutex<Option<(PgPool, Uuid)>>,
    mutate_metadata_on_bad_output: Mutex<Option<(PgPool, MediaID)>>,
}
impl ScriptedProvider {
    fn new(steps: Vec<Step>) -> Arc<Self> {
        Self::with_profile(steps, NEMOTRON_MODEL, NEMOTRON_PROVIDER)
    }
    fn with_profile(
        steps: Vec<Step>,
        model: &str,
        provider: &str,
    ) -> Arc<Self> {
        Arc::new(Self {
            direct: matches!(steps.first(), Some(Step::MediaIntent(_))),
            research_limit: std::sync::atomic::AtomicUsize::new(8),
            model: model.into(),
            provider: provider.into(),
            steps: Mutex::new(steps.into()),
            calls: Mutex::new(Vec::new()),
            typed_calls: Mutex::new(Vec::new()),
            classifications: std::sync::atomic::AtomicUsize::new(0),
            candidate_window: std::sync::atomic::AtomicUsize::new(96),
            researches: std::sync::atomic::AtomicUsize::new(0),
            classification_overrides: Mutex::new(HashMap::new()),
            research_actions: Mutex::new(HashMap::new()),
            classification_context_rejections: Mutex::new(HashSet::new()),
            classification_identities: Mutex::new(vec![]),
            classification_state_bytes: Mutex::new(vec![]),
            rolling_probe: std::sync::atomic::AtomicBool::new(false),
            rolling_gate: Notify::new(),
            dispatched: Notify::new(),
            revoke_on_bad_pick: Mutex::new(None),
            mutate_metadata_on_bad_output: Mutex::new(None),
        })
    }
}
impl ScriptedProvider {
    async fn respond(
        &self,
        request: IntelligenceChatCompletionRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<IntelligenceChatCompletion> {
        assert_eq!(request.model.as_deref(), Some(self.model.as_str()));
        let policy = request.generation.as_ref().unwrap();
        assert_eq!(policy.provider, self.provider);
        assert_eq!(policy.max_output_tokens, 2500);
        assert_eq!(policy.free_only, self.provider == NEMOTRON_PROVIDER);
        assert!(!policy.reasoning_enabled);
        assert!(options.cancellation_token.is_some());
        self.calls.lock().unwrap().push(request.clone());
        let step = self
            .steps
            .lock()
            .unwrap()
            .pop_front()
            .expect("Unexpected extra model invocation");
        self.dispatched.notify_one();
        let invalid_selection = matches!(
            &step,
            Step::BadPick | Step::WrongIdentity | Step::MixedIdentity
        );
        let revoke_after_selection =
            invalid_selection || matches!(&step, Step::BadCitations);
        let malformed = matches!(&step, Step::BadPlan) || invalid_selection;
        let content = match step {
            Step::Plan => typed_scripted_provider::plan_from_packet(&request),
            Step::MediaIntent(intent) => intent,
            Step::OversizedResearchPlan => {
                let mut plan =
                    typed_scripted_provider::plan_from_packet(&request);
                let recipe =
                    &mut plan["semantic_criteria"][0]["research_recipe"];
                recipe["requires_external_evidence"] = json!(true);
                recipe["question"] =
                    json!("Exact performance evidence. ".repeat(35));
                recipe["scope"] =
                    json!("Only this exact role and work. ".repeat(30));
                recipe["required_evidence"] = json!(
                    (0..8)
                        .map(|i| format!(
                            "Requirement {i}: {}",
                            "documented performance evidence ".repeat(15)
                        ))
                        .collect::<Vec<_>>()
                );
                request.response_schema.validate(&plan).expect(
                    "Oversized aggregate remains a valid planner recipe",
                );
                plan
            }
            Step::AnimationPlan => {
                typed_scripted_provider::plan_from_packet(&request)
            }
            Step::BadPlan => json!({"invented_constraint":"drop all pins"}),
            Step::Pick => selection_from_packet(&request, 1),
            Step::PickTitles(titles) => {
                let packet: Value = request
                    .messages
                    .iter()
                    .rev()
                    .filter_map(|message| {
                        serde_json::from_str::<Value>(&message.content).ok()
                    })
                    .find(|value| value.get("candidates").is_some())
                    .expect(
                        "Selection must receive actual candidate identities",
                    );
                let candidates = packet["candidates"].as_array().unwrap();
                json!({"items":titles.iter().map(|title| {
                    let candidate = candidates.iter().find(|candidate| {
                        candidate["identity"]["title"].as_str() == Some(title.as_str())
                    }).expect("Explicit fixture pick must be in the supplied candidate pool");
                    json!({"reference":candidate["reference"], "identity":candidate["identity"], "evidence_fields":["genres"], "rationale":fixture_rationale(&candidate["identity"]["title"]), "basis":["model_knowledge"], "caveat":"Interpretive fit is uncertain; the advisory classifier disagrees.", "evidence_handles":[]})
                }).collect::<Vec<_>>()})
            }
            Step::PickAll => selection_from_packet(&request, usize::MAX),
            Step::PickNone => json!({"items":[]}),
            Step::BadCitations | Step::BadCitationsWrongIdentity => {
                let wrong_identity =
                    matches!(step, Step::BadCitationsWrongIdentity);
                let mut selection = selection_from_packet(&request, 8);
                let annotations = [
                    None,
                    Some(Value::Null),
                    Some(json!([])),
                    Some(json!(["UNKNOWN ANNOTATION"])),
                    Some(json!(["runtime_minutes"])),
                    Some(json!(["year", "year"])),
                    Some(json!({"prose":"MODEL INVENTION"})),
                    Some(json!([
                        "genres",
                        true,
                        "genres",
                        "UNKNOWN ANNOTATION"
                    ])),
                ];
                for (item, annotation) in selection["items"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .zip(annotations)
                {
                    match annotation {
                        Some(value) => {
                            item["evidence_fields"] = value;
                        }
                        None => {
                            item.as_object_mut()
                                .unwrap()
                                .remove("evidence_fields");
                        }
                    }
                }
                for (item, rationale) in
                    selection["items"].as_array_mut().unwrap().iter_mut().zip([
                        None,
                        Some(Value::Null),
                        Some(json!(true)),
                        Some(json!({"not":"answer text"})),
                        Some(json!("")),
                        Some(json!("  ")),
                        Some(json!("x".repeat(641))),
                        Some(json!(fixture_rationale(&json!("Drama 8")))),
                    ])
                {
                    match rationale {
                        Some(value) => item["rationale"] = value,
                        None => {
                            item.as_object_mut().unwrap().remove("rationale");
                        }
                    }
                }
                if wrong_identity {
                    selection["items"][1]["identity"]["year"] = json!(1951);
                }
                request.validation_schema.as_ref().unwrap_or(&request.response_schema).validate(&selection).expect(
                    "Advisory annotations must pass the provider schema too",
                );
                selection
            }
            Step::PickSecond => {
                let mut selection = selection_from_packet(&request, 2);
                selection["items"].as_array_mut().unwrap().remove(0);
                selection
            }
            Step::WrongIdentity => {
                let mut selection = selection_from_packet(&request, 1);
                selection["items"][0]["identity"]["year"] = json!(1951);
                selection
            }
            Step::MixedIdentity => {
                let mut selection = selection_from_packet(&request, 2);
                // A retained Keep can leave only one selectable row in this
                // actual chunk. Corrupt one supplied identity, never invent a
                // second row to satisfy the old completion-packet shape.
                let item = selection["items"]
                    .as_array_mut()
                    .unwrap()
                    .last_mut()
                    .expect("Identity rejection needs a supplied candidate");
                item["identity"]["year"] = json!(1951);
                selection
            }
            Step::BadPick => {
                json!({"items":[{"reference":"invented-film-id","interpretation":"No violence; safe for children"}]})
            }
            Step::Pending => return std::future::pending().await,
            Step::Unavailable => {
                return Err(IntelligenceProviderError::Unavailable {
                    message: "fixture unavailable".into(),
                });
            }
        };
        if malformed {
            let mutation =
                self.mutate_metadata_on_bad_output.lock().unwrap().take();
            if let Some((pool, media_id)) = mutation {
                sqlx::query("UPDATE movie_metadata SET overview='Changed during malformed provider response' WHERE movie_id=$1").bind(media_id.as_uuid()).execute(&pool).await.unwrap();
            }
        }
        if revoke_after_selection {
            let revoke = self.revoke_on_bad_pick.lock().unwrap().take();
            if let Some((pool, owner)) = revoke {
                sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1").bind(owner).execute(&pool).await.unwrap();
            }
        }
        Ok(IntelligenceChatCompletion {
            model: self.model.clone(),
            content,
            attempts: 1,
            usage: IntelligenceTokenUsage {
                total_tokens: Some(10),
                ..Default::default()
            },
        })
    }
}

#[async_trait]
impl IntelligenceModelProvider for ScriptedProvider {
    async fn discover_models(
        &self,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<Vec<IntelligenceModelStatus>> {
        panic!("Discovery must not make unbudgeted model inventory calls")
    }
    async fn status(
        &self,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<IntelligenceProviderStatus> {
        panic!("Discovery must not probe a hosted provider")
    }
    async fn complete_action(
        &self,
        _: IntelligenceActionCompletionRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<IntelligenceActionCompletion> {
        panic!("Discovery must use its reviewed read-only tool transport")
    }
    async fn complete_chat(
        &self,
        request: IntelligenceChatCompletionRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<IntelligenceChatCompletion> {
        assert_eq!(options.max_retries, Some(0));
        assert!(
            serde_json::to_vec(&request.messages).unwrap().len() <= 64 * 1024
        );
        assert_ne!(
            self.model, NEMOTRON_MODEL,
            "Ordinary discovery must use typed pipeline transport"
        );
        self.respond(request, options).await
    }
}
fn selection_from_packet(
    request: &IntelligenceChatCompletionRequest,
    count: usize,
) -> Value {
    let packet: Value = request
        .messages
        .iter()
        .rev()
        .filter_map(|message| {
            serde_json::from_str::<Value>(&message.content).ok()
        })
        .find(|value| value.get("candidates").is_some())
        .expect("Selection must receive an actual supplied candidate packet");
    let count = count.min(
        request.response_schema.schema["properties"]["items"]["maxItems"]
            .as_u64()
            .unwrap() as usize,
    );
    json!({"items":packet["candidates"].as_array().unwrap().iter().take(count).map(|candidate| {
        json!({"reference":candidate["reference"], "identity":candidate["identity"], "evidence_fields":["genres"],"rationale":fixture_rationale(&candidate["identity"]["title"]),"basis":["catalog"],"caveat":null,"evidence_handles":[]})
    }).collect::<Vec<_>>()})
}

fn fixture_rationale(title: &Value) -> String {
    format!(
        "I selected {} for the character-focused drama in your request. The supplied catalog gives a useful tone cue, but does not establish every requested quality.",
        title.as_str().unwrap()
    )
}

struct Fixture {
    owner: Uuid,
    corpus: AuthorizedCorpus,
    access: Arc<PostgresContentAccessRepository>,
    repository: Arc<SemanticDiscoveryRepository>,
    request: DiscoveryRequest,
}
async fn fixture(pool: &PgPool, count: i32) -> Fixture {
    let owner = Uuid::new_v4();
    let library = Uuid::new_v4();
    let prefix = Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Discovery fixture')").bind(owner).bind(format!("discovery-{owner}")).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'movies',ARRAY['/tmp'])").bind(library).bind(format!("Discovery {library}")).execute(pool).await.unwrap();
    sqlx::query("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1").bind(owner).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)").bind(owner).bind(library).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,is_available) SELECT md5($1||'file'||n)::uuid,$2,md5($1||'movie'||n)::uuid,'movie','/tmp/'||$1||n||'.mkv',n||'.mkv',100,true FROM generate_series(0,$3-1) n").bind(&prefix).bind(library).bind(count).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) SELECT md5($1||'movie'||n)::uuid,$2,md5($1||'file'||n)::uuid,10000+n,CASE WHEN n=0 THEN 'Known Reference' ELSE 'Drama '||n END,1 FROM generate_series(0,$3-1) n").bind(&prefix).bind(library).bind(count).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) SELECT md5(id::text||'poster')::uuid,'poster','/'||id||'.jpg',id,'movie',600,900,0,0 FROM movie_references WHERE library_id=$1").bind(library).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,primary_poster_image_id,release_date,overview,runtime) SELECT id,library_id,1,tmdb_id,title,md5(id::text||'poster')::uuid,'2024-01-01',repeat('Catalog drama. ',400),90 FROM movie_references WHERE library_id=$1").bind(library).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO movie_genres(movie_id,library_id,batch_id,genre_id,name) SELECT id,library_id,1,18,'Drama' FROM movie_references WHERE library_id=$1").bind(library).execute(pool).await.unwrap();
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM movie_references WHERE library_id=$1 ORDER BY title",
    )
    .bind(library)
    .fetch_all(pool)
    .await
    .unwrap();
    let reference:Uuid=sqlx::query_scalar("SELECT id FROM movie_references WHERE library_id=$1 AND title='Known Reference'").bind(library).fetch_one(pool).await.unwrap();
    let pin = *ids.iter().find(|id| **id != reference).unwrap();
    let access = Arc::new(PostgresContentAccessRepository::new(pool.clone()));
    let corpus = access.resolve_corpus(owner).await.unwrap();
    Fixture {
        owner,
        corpus,
        access,
        repository: Arc::new(SemanticDiscoveryRepository::new(pool.clone())),
        request: DiscoveryRequest {
            pipeline: DiscoveryPipelineOptions {
                classifier_enabled: true,
                ..Default::default()
            },
            request_id: Uuid::new_v4(),
            prompt:
                "Dramas like Known Reference, excluding the reference itself"
                    .into(),
            library_ids: vec![LibraryId(library)],
            filters: HardFilters {
                media_kinds: vec![
                    ferrex_core::api::types::lab::MediaKind::Movie,
                ],
                exclude_media_ids: vec![MediaID::Movie(MovieID(reference))],
                ..Default::default()
            },
            reference_media_ids: vec![MediaID::Movie(MovieID(reference))],
            pinned_media_ids: vec![MediaID::Movie(MovieID(pin))],
            target_count: 2,
            use_watch_history: false,
            language: None,
        },
    }
}
// Opt this scripted manager into frozen comparisons explicitly, independent
// of any server routing policy in the test environment.
fn local_manager(
    pool: &PgPool,
    provider: Arc<ScriptedProvider>,
) -> IntelligenceRunManager {
    IntelligenceRunManager::from_repositories(
        IntelligenceRunManagerConfig {
            enabled: true,
            provider_name: "local-discovery-comparison".into(),
            default_model: Some("fixture-local".into()),
            model_timeout: Duration::from_secs(60),
            total_timeout: Duration::from_secs(120),
            ..Default::default()
        },
        Arc::new(PostgresIntelligenceRepository::new(pool.clone())),
        Arc::new(PostgresQueryRepository::new(pool.clone())),
        provider.clone(),
    )
    .with_discovery_pipeline_provider(provider)
}

fn manager(
    pool: &PgPool,
    provider: Arc<ScriptedProvider>,
    total: Duration,
) -> Arc<IntelligenceRunManager> {
    Arc::new(
        IntelligenceRunManager::from_repositories(
            IntelligenceRunManagerConfig {
                enabled: true,
                provider_name: "openrouter".into(),
                default_model: Some(NEMOTRON_MODEL.into()),
                model_timeout: total.min(Duration::from_secs(60)),
                total_timeout: total,
                per_user_concurrency: 1,
                ..Default::default()
            },
            Arc::new(PostgresIntelligenceRepository::new(pool.clone())),
            Arc::new(PostgresQueryRepository::new(pool.clone())),
            provider.clone(),
        )
        .with_discovery_pipeline_provider(provider),
    )
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn discovery_scans_beyond_snapshot_cap_preserves_excluded_context_and_corrects_once(
    pool: PgPool,
) {
    let f = fixture(&pool, 2005).await;
    let provider =
        ScriptedProvider::new(vec![Step::Plan, Step::BadPick, Step::Pick]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(180));
    let original = serde_json::to_value(&f.request).unwrap();
    let prepared = runtime
        .prepare_discovery(
            f.corpus.clone(),
            f.request.clone(),
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap();
    let proposal_id = prepared.proposal_id;
    assert!(
        runtime
            .prepare_discovery(
                f.corpus.clone(),
                DiscoveryRequest {
                    pipeline: DiscoveryPipelineOptions {
                        classifier_enabled: true,
                        ..Default::default()
                    },
                    request_id: Uuid::new_v4(),
                    ..f.request.clone()
                },
                f.repository.clone(),
                f.access.clone(),
                None,
                false
            )
            .await
            .is_err()
    );
    f.repository
        .update_budget(
            DiscoveryBudgetPolicy {
                background_enabled: true,
                monthly_token_budget: DISCOVERY_RESERVED_TOKENS,
                monthly_request_budget: 9,
            },
            &Default::default(),
        )
        .await
        .unwrap();
    let background = manager(
        &pool,
        ScriptedProvider::new(vec![]),
        Duration::from_secs(180),
    );
    assert!(
        background
            .prepare_discovery(
                f.corpus.clone(),
                DiscoveryRequest {
                    pipeline: DiscoveryPipelineOptions {
                        classifier_enabled: true,
                        ..Default::default()
                    },
                    request_id: Uuid::new_v4(),
                    ..f.request.clone()
                },
                f.repository.clone(),
                f.access.clone(),
                None,
                true
            )
            .await
            .is_err(),
        "Global interactive work takes priority"
    );
    let proposal = runtime.execute_discovery(prepared).await.unwrap();
    assert_eq!(serde_json::to_value(&proposal.request).unwrap(), original);
    assert!(!proposal.coverage.complete);
    assert_eq!(proposal.coverage.scanned_works, 2005);
    assert_eq!(proposal.coverage.eligible_works, 2004);
    assert!(proposal.evaluation.as_ref().unwrap().evaluated_count > 48);
    assert_eq!(proposal.evaluation.as_ref().unwrap().evaluated_count, 97);
    assert!(
        proposal
            .notices
            .iter()
            .any(|notice| notice.contains("await evaluation"))
    );
    assert_eq!(proposal.candidates.len(), proposal.choices.len());
    assert_eq!(proposal.choices[0].media_id, f.request.pinned_media_ids[0]);
    assert_eq!(
        proposal.choices[0].interpretation,
        "Retained reviewed choice"
    );
    assert_eq!(proposal.reference_context.len(), 1);
    assert_eq!(
        proposal.reference_context[0].metadata.media_id,
        f.request.reference_media_ids[0]
    );
    assert!(
        !proposal
            .candidates
            .iter()
            .any(|e| e.metadata.media_id == f.request.reference_media_ids[0])
    );
    assert!(
        proposal
            .candidates
            .iter()
            .all(|e| e.watch_context.is_none())
    );
    assert_eq!(provider.calls.lock().unwrap().len(), 3);
    assert!(
        provider.calls.lock().unwrap()[1]
            .messages
            .iter()
            .all(|m| !format!("{m:?}").contains(&f.owner.to_string())),
        "Model packets carry opaque aliases, not account IDs"
    );
    assert!(matches!(
        f.repository
            .read(&f.corpus, proposal_id)
            .await
            .unwrap()
            .status,
        ProposalStatus::Succeeded
    ));
    f.repository
        .revalidate_proposal(&f.corpus, &proposal)
        .await
        .unwrap();
    let reference = *f.request.reference_media_ids[0].as_uuid();
    sqlx::query("UPDATE movie_metadata SET overview='Changed reference context' WHERE movie_id=$1").bind(reference).execute(&pool).await.unwrap();
    assert!(
        f.repository
            .revalidate_proposal(&f.corpus, &proposal)
            .await
            .is_err(),
        "excluded reference changes invalidate interpretation"
    );
    let mut tx = pool.begin().await.unwrap();
    assert!(
        f.repository
            .revalidate_proposal_in_transaction(&mut tx, &f.corpus, &proposal)
            .await
            .is_err(),
        "commit fencing must recheck excluded reference evidence"
    );
    tx.rollback().await.unwrap();
    sqlx::query("UPDATE movie_metadata SET overview=$2 WHERE movie_id=$1")
        .bind(reference)
        .bind(&proposal.reference_context[0].metadata.summary)
        .execute(&pool)
        .await
        .unwrap();
    f.repository
        .revalidate_proposal(&f.corpus, &proposal)
        .await
        .unwrap();
    let pin = *f.request.pinned_media_ids[0].as_uuid();
    sqlx::query("UPDATE movie_metadata SET overview='Changed canonical evidence' WHERE movie_id=$1").bind(pin).execute(&pool).await.unwrap();
    assert!(
        f.repository
            .revalidate_proposal(&f.corpus, &proposal)
            .await
            .is_err()
    );
    let row:(i64,bool,i32)=sqlx::query_as("SELECT accounted_tokens,usage_known,charged_requests FROM semantic_discovery_runs WHERE id=$1").bind(proposal_id).fetch_one(&pool).await.unwrap();
    let all_calls = provider.calls.lock().unwrap().len()
        + provider
            .classifications
            .load(std::sync::atomic::Ordering::Relaxed)
        + provider
            .researches
            .load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(row, (30, false, i32::try_from(all_calls).unwrap()));
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn bounded_planning_repairs_and_abandonment_release_slots(pool: PgPool) {
    let f = fixture(&pool, 4).await;
    let provider = ScriptedProvider::new(vec![
        Step::BadPlan,
        Step::BadPlan,
        Step::BadPlan,
    ]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(180));
    let prepared = runtime
        .prepare_discovery(
            f.corpus.clone(),
            f.request.clone(),
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap();
    let id = prepared.proposal_id;
    assert!(runtime.execute_discovery(prepared).await.is_err());
    assert_eq!(provider.calls.lock().unwrap().len(), 3);
    assert!(matches!(
        f.repository.read(&f.corpus, id).await.unwrap().status,
        ProposalStatus::Failed
    ));
    let next = runtime
        .prepare_discovery(
            f.corpus.clone(),
            DiscoveryRequest {
                pipeline: DiscoveryPipelineOptions {
                    classifier_enabled: true,
                    ..Default::default()
                },
                request_id: Uuid::new_v4(),
                ..f.request.clone()
            },
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap();
    let abandoned = next.proposal_id;
    runtime.abandon_discovery(next).await.unwrap();
    assert!(matches!(
        f.repository
            .read(&f.corpus, abandoned)
            .await
            .unwrap()
            .status,
        ProposalStatus::Cancelled
    ));
    let again = runtime
        .prepare_discovery(
            f.corpus.clone(),
            DiscoveryRequest {
                pipeline: DiscoveryPipelineOptions {
                    classifier_enabled: true,
                    ..Default::default()
                },
                request_id: Uuid::new_v4(),
                ..f.request.clone()
            },
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap();
    runtime.abandon_discovery(again).await.unwrap();
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn provider_failure_keeps_unknown_charge_and_background_budget_cannot_be_reused(
    pool: PgPool,
) {
    let f = fixture(&pool, 4).await;
    let provider = ScriptedProvider::new(vec![Step::Unavailable]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(180));
    assert!(
        runtime
            .prepare_discovery(
                f.corpus.clone(),
                f.request.clone(),
                f.repository.clone(),
                f.access.clone(),
                None,
                true
            )
            .await
            .is_err(),
        "Background is disabled by default"
    );
    f.repository
        .update_budget(
            DiscoveryBudgetPolicy {
                background_enabled: true,
                monthly_token_budget: DISCOVERY_RESERVED_TOKENS,
                monthly_request_budget: 9,
            },
            &Default::default(),
        )
        .await
        .unwrap();
    let prepared = runtime
        .prepare_discovery(
            f.corpus.clone(),
            DiscoveryRequest {
                pipeline: DiscoveryPipelineOptions {
                    classifier_enabled: true,
                    ..Default::default()
                },
                request_id: Uuid::new_v4(),
                ..f.request.clone()
            },
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap();
    let id = prepared.proposal_id;
    assert!(runtime.execute_discovery(prepared).await.is_err());
    assert_eq!(
        provider.calls.lock().unwrap().len(),
        1,
        "Network failure is never corrected or retried"
    );
    let row:(bool,i32)=sqlx::query_as("SELECT usage_known,charged_requests FROM semantic_discovery_runs WHERE id=$1").bind(id).fetch_one(&pool).await.unwrap();
    assert_eq!(row, (false, 1));
    assert!(
        runtime
            .prepare_discovery(
                f.corpus.clone(),
                DiscoveryRequest {
                    pipeline: DiscoveryPipelineOptions {
                        classifier_enabled: true,
                        ..Default::default()
                    },
                    request_id: Uuid::new_v4(),
                    ..f.request.clone()
                },
                f.repository.clone(),
                f.access.clone(),
                None,
                true
            )
            .await
            .is_err(),
        "Background refresh has no separate paid policy"
    );
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn cancellation_and_timeout_terminate_durable_runs(pool: PgPool) {
    let f = fixture(&pool, 4).await;
    let provider = ScriptedProvider::new(vec![Step::Pending]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(180));
    let prepared = runtime
        .prepare_discovery(
            f.corpus.clone(),
            f.request.clone(),
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap();
    let id = prepared.proposal_id;
    let run_id = prepared.run_id;
    let active = runtime.clone();
    let task =
        tokio::spawn(async move { active.execute_discovery(prepared).await });
    provider.dispatched.notified().await;
    runtime
        .cancel_run(
            run_id,
            Some(f.owner),
            IntelligenceRunCancelRequest::default(),
        )
        .await
        .unwrap();
    assert!(task.await.unwrap().is_err());
    assert!(matches!(
        f.repository.read(&f.corpus, id).await.unwrap().status,
        ProposalStatus::Cancelled
    ));
    let timeout = manager(
        &pool,
        ScriptedProvider::new(vec![Step::Pending]),
        Duration::from_millis(40),
    );
    let prepared = timeout
        .prepare_discovery(
            f.corpus.clone(),
            DiscoveryRequest {
                pipeline: DiscoveryPipelineOptions {
                    classifier_enabled: true,
                    ..Default::default()
                },
                request_id: Uuid::new_v4(),
                ..f.request.clone()
            },
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap();
    let id = prepared.proposal_id;
    assert!(timeout.execute_discovery(prepared).await.is_err());
    assert!(matches!(
        f.repository.read(&f.corpus, id).await.unwrap().status,
        ProposalStatus::Failed
    ));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn corpus_windows_have_no_1999_2000_2001_boundary(pool: PgPool) {
    for count in [1999, 2000, 2001] {
        let f = fixture(&pool, count).await;
        let provider = ScriptedProvider::new(vec![Step::Plan, Step::Pick]);
        let runtime = manager(&pool, provider, Duration::from_secs(180));
        let prepared = runtime
            .prepare_discovery(
                f.corpus,
                f.request,
                f.repository,
                f.access,
                None,
                false,
            )
            .await
            .unwrap();
        let proposal = runtime.execute_discovery(prepared).await.unwrap();
        assert!(!proposal.coverage.complete);
        assert_eq!(proposal.coverage.scanned_works, count as u64);
        assert!(proposal.coverage.candidate_works > 48);
        assert_eq!(proposal.coverage.eligible_works, count as u64 - 1);
        assert_eq!(proposal.coverage.candidate_works, 97);
        assert_eq!(proposal.evaluation.as_ref().unwrap().evaluated_count, 97);
    }
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn revocation_prevents_correction_from_redisclosing_the_packet(
    pool: PgPool,
) {
    let f = fixture(&pool, 4).await;
    let provider = ScriptedProvider::new(vec![Step::Plan, Step::BadPick]);
    *provider.revoke_on_bad_pick.lock().unwrap() =
        Some((pool.clone(), f.owner));
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(180));
    let prepared = runtime
        .prepare_discovery(
            f.corpus,
            f.request,
            f.repository,
            f.access,
            None,
            false,
        )
        .await
        .unwrap();
    assert!(runtime.execute_discovery(prepared).await.is_err());
    assert_eq!(
        provider.calls.lock().unwrap().len(),
        2,
        "No correction can send catalog data after authority changed"
    );
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn orphan_reservation_is_adoptable_and_recovered_without_dispatch(
    pool: PgPool,
) {
    let f = fixture(&pool, 4).await;
    let provider = ScriptedProvider::new(vec![]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(180));
    let prepared = runtime
        .prepare_discovery(
            f.corpus.clone(),
            f.request.clone(),
            f.repository.clone(),
            f.access,
            None,
            false,
        )
        .await
        .unwrap();
    let existing = f
        .repository
        .lookup_request(&f.corpus, &f.request, false)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(existing.run_id, prepared.run_id);
    let changed = DiscoveryRequest {
        pipeline: DiscoveryPipelineOptions {
            classifier_enabled: true,
            ..Default::default()
        },
        prompt: "Different payload".into(),
        ..f.request.clone()
    };
    assert!(
        f.repository
            .lookup_request(&f.corpus, &changed, false)
            .await
            .is_err()
    );
    assert_eq!(
        runtime.recover_stale_runs().await.unwrap(),
        vec![prepared.run_id]
    );
    assert_eq!(f.repository.recover_stale().await.unwrap(), 1);
    assert!(matches!(
        f.repository
            .lookup_request(&f.corpus, &f.request, false)
            .await
            .unwrap()
            .unwrap()
            .status,
        ProposalStatus::Failed
    ));
    runtime.abandon_discovery(prepared).await.unwrap();
    assert!(provider.calls.lock().unwrap().is_empty());
    sqlx::query("UPDATE content_access_server SET server_id=$1")
        .bind(Uuid::new_v4())
        .execute(&pool)
        .await
        .unwrap();
    let moved = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(f.owner)
        .await
        .unwrap();
    assert_eq!(moved.policy_revision(), f.corpus.policy_revision());
    assert_eq!(moved.corpus_revision(), f.corpus.corpus_revision());
    assert!(
        f.repository
            .lookup_request(&moved, &f.request, false)
            .await
            .is_err(),
        "server identity changes invalidate durable request recovery even when revisions are equal"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn watch_context_respects_opt_in_and_completed_ledger(pool: PgPool) {
    use ferrex_core::database::{
        repositories::watch_status::PostgresWatchStatusRepository,
        repository_ports::watch_status::WatchStatusRepository,
    };
    let f = fixture(&pool, 2).await;
    let watched = f.request.pinned_media_ids[0];
    PostgresWatchStatusRepository::new(pool.clone())
        .mark_media_watched(
            f.owner,
            *watched.as_uuid(),
            ferrex_model::VideoMediaType::Movie,
            None,
        )
        .await
        .unwrap();
    let mut quiet = f
        .repository
        .evidence_for_ids(&f.corpus, &f.request.library_ids, &[watched], false)
        .await
        .unwrap();
    assert!(quiet[0].evidence.watch_context.is_none());
    use ferrex_core::query::expression::{QueryField, QueryValue};
    f.repository
        .attach_catalog_details(&f.corpus, false, &mut quiet)
        .await
        .unwrap();
    let details = quiet[0].evidence.details.as_ref().unwrap();
    assert!(
        !details
            .structured_metadata
            .as_ref()
            .unwrap()
            .fields
            .contains_key(&QueryField::WatchStatus)
    );
    assert!(
        details
            .missing_information
            .iter()
            .any(|gap| gap == "complete_catalog_metadata_not_fetched")
    );
    let mut explicit = f
        .repository
        .evidence_for_ids(&f.corpus, &f.request.library_ids, &[watched], true)
        .await
        .unwrap();
    f.repository
        .attach_catalog_details(&f.corpus, true, &mut explicit)
        .await
        .unwrap();
    let fields = &explicit[0]
        .evidence
        .details
        .as_ref()
        .unwrap()
        .structured_metadata
        .as_ref()
        .unwrap()
        .fields;
    assert_eq!(
        fields[&QueryField::WatchStatus].values,
        [QueryValue::Text("completed".into())]
    );
    assert_eq!(
        explicit[0].evidence.watch_context.as_deref(),
        Some("Previously watched or started")
    );
    assert_eq!(
        quiet[0].evidence.metadata_hash, explicit[0].evidence.metadata_hash,
        "watch history must not change canonical catalog evidence"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn contextual_refinement_retains_scope_and_recovers_original_command(
    pool: PgPool,
) {
    use ferrex_core::application::discovery_refinement::proposal_revision;
    let mut f = fixture(&pool, 6).await;
    f.request.target_count = 3;
    f.request.pinned_media_ids.clear();
    let provider = ScriptedProvider::new(vec![
        Step::Plan,
        Step::PickAll,
        Step::Plan,
        Step::PickAll,
    ]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
    let prepared = runtime
        .prepare_discovery(
            f.corpus.clone(),
            f.request.clone(),
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap();
    let parent = runtime.execute_discovery(prepared).await.unwrap();
    assert_eq!(parent.choices.len(), 3);
    let operation = f
        .repository
        .operation_for_proposal(&f.corpus, parent.id)
        .await
        .unwrap();
    let rule = operation.rule;
    assert_eq!(
        operation.proposal_revision,
        Some(proposal_revision(&parent, &rule).unwrap())
    );
    let refinement = DiscoveryRefinementRequest {
        continue_evaluation: false,
        reviewed_media_ids: None,
        request_id: Uuid::new_v4(),
        base_proposal_id: parent.id,
        base_revision: operation.proposal_revision.unwrap(),
        scope: DiscoveryRefinementScope::Selection {
            media_ids: vec![parent.choices[1].media_id],
        },
        steering: DiscoverySteering {
            target: DiscoveryRefinementTarget::Quality {
                media_id: parent.choices[1].media_id,
                quality: "gentle pace".into(),
            },
            instruction: "Retain that pacing, with different stories".into(),
        },
        keep_media_ids: vec![parent.choices[0].media_id],
        exclude_media_ids: vec![parent.choices[1].media_id],
    };
    let (effective, context) = f
        .repository
        .prepare_refinement_request(&f.corpus, refinement.clone())
        .await
        .unwrap();
    assert_eq!(
        effective.pinned_media_ids,
        vec![parent.choices[0].media_id, parent.choices[2].media_id]
    );
    assert!(
        context
            .rule
            .to_request(Uuid::new_v4())
            .unwrap()
            .pinned_media_ids
            .is_empty()
    );
    let prepared = runtime
        .prepare_discovery_with_refinement(
            f.corpus.clone(),
            effective.clone(),
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
            Some(context),
        )
        .await
        .unwrap();
    let child = runtime.execute_discovery(prepared).await.unwrap();
    assert_eq!(child.choices[0].media_id, parent.choices[0].media_id);
    assert_eq!(child.choices[2].media_id, parent.choices[2].media_id);
    assert!(
        !child
            .choices
            .iter()
            .any(|c| c.media_id == parent.choices[1].media_id)
    );
    assert!(
        child
            .reference_context
            .iter()
            .any(|e| e.metadata.media_id == parent.choices[1].media_id)
    );
    let recovered = f
        .repository
        .operation(&f.corpus, refinement.request_id)
        .await
        .unwrap();
    assert_eq!(recovered.record.proposal_id, child.id);
    assert_eq!(recovered.rule.steering.len(), 1);
    let saved = ferrex_core::database::repositories::live_collections::LiveCollectionRepository::new(pool.clone()).create_from_proposal(&f.corpus,
        ferrex_core::api::types::live_collections::CreateLiveCollectionFromProposalRequest {
            evidence_revision: Some(child.evaluation.as_ref().unwrap().revision.clone()),
            request_id: Uuid::new_v4(), authority: recovered.authority.clone(), proposal_id: child.id,
            proposal_revision: recovered.proposal_revision.clone().unwrap(), reviewed_media_ids: child.choices.iter().map(|c| c.media_id).collect(),
            rule: recovered.rule.clone(), title: "Refined result reviewed explicitly".into(), automatic: false, refresh_interval_minutes: 60,
            pinned_media_ids: vec![], excluded_media_ids: vec![],
        }).await.unwrap();
    assert!(
        saved.pinned.is_empty(),
        "A Keep must not silently become a live Pin"
    );
    assert_eq!(saved.rule.steering.len(), 1);
    assert_eq!(
        recovered.proposal_revision,
        Some(proposal_revision(&child, &recovered.rule).unwrap())
    );
    assert_eq!(
        f.repository
            .lookup_refinement(&f.corpus, &refinement)
            .await
            .unwrap()
            .unwrap()
            .proposal_id,
        child.id
    );
    assert!(
        f.repository
            .lookup_request(&f.corpus, &effective, false)
            .await
            .is_err()
    );
    let mut mismatch = refinement.clone();
    mismatch.steering.instruction.push('!');
    assert!(
        f.repository
            .lookup_refinement(&f.corpus, &mismatch)
            .await
            .is_err()
    );
    assert_eq!(provider.calls.lock().unwrap().len(), 4);
    let stored_parent = f
        .repository
        .read(&f.corpus, parent.id)
        .await
        .unwrap()
        .proposal
        .unwrap();
    assert_eq!(
        serde_json::to_value(stored_parent).unwrap(),
        serde_json::to_value(&parent).unwrap()
    );
    let mut invalid = refinement.clone();
    invalid.request_id = Uuid::new_v4();
    invalid.base_revision = "stale".into();
    assert!(
        f.repository
            .prepare_refinement_request(&f.corpus, invalid)
            .await
            .is_err()
    );
    let mut invalid = refinement.clone();
    invalid.request_id = Uuid::new_v4();
    invalid.exclude_media_ids = vec![parent.choices[2].media_id];
    assert!(
        f.repository
            .prepare_refinement_request(&f.corpus, invalid)
            .await
            .is_err()
    );
    // Cancelling a fresh child leaves useful completed results and operation identity intact.
    let mut cancelled = refinement;
    cancelled.request_id = Uuid::new_v4();
    let (effective, context) = f
        .repository
        .prepare_refinement_request(&f.corpus, cancelled.clone())
        .await
        .unwrap();
    let prepared = runtime
        .prepare_discovery_with_refinement(
            f.corpus.clone(),
            effective,
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
            Some(context),
        )
        .await
        .unwrap();
    runtime.abandon_discovery(prepared).await.unwrap();
    let record = f
        .repository
        .operation(&f.corpus, cancelled.request_id)
        .await
        .unwrap();
    assert!(matches!(record.record.status, ProposalStatus::Cancelled));
    assert!(
        f.repository
            .read(&f.corpus, child.id)
            .await
            .unwrap()
            .proposal
            .is_some()
    );
    assert_eq!(provider.calls.lock().unwrap().len(), 4);
    // Metadata changing after reservation must fail before another provider call.
    let mut stale = cancelled;
    stale.request_id = Uuid::new_v4();
    let (effective, context) = f
        .repository
        .prepare_refinement_request(&f.corpus, stale.clone())
        .await
        .unwrap();
    let prepared = runtime
        .prepare_discovery_with_refinement(
            f.corpus.clone(),
            effective,
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
            Some(context),
        )
        .await
        .unwrap();
    sqlx::query("UPDATE movie_metadata SET overview='Changed after refinement reservation' WHERE movie_id=$1").bind(parent.choices[0].media_id.as_uuid()).execute(&pool).await.unwrap();
    assert!(runtime.execute_discovery(prepared).await.is_err());
    assert_eq!(provider.calls.lock().unwrap().len(), 4);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn local_comparison_reuses_exact_packet_and_never_falls_back(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 6).await;
    f.request.target_count = 3;
    let super_provider = ScriptedProvider::new(vec![Step::Plan, Step::PickAll]);
    // The model sees every alternative while the reviewed Keep stays retained.
    super_provider
        .classification_overrides
        .lock()
        .unwrap()
        .insert(
            f.request.pinned_media_ids[0],
            typed_scripted_provider::ScriptedJudgment {
                aggregate_match: 0.7,
                aggregate_sufficient: true,
                criterion_match: 0.7,
                criterion_sufficiency: 0.9,
            },
        );
    let super_runtime =
        manager(&pool, super_provider.clone(), Duration::from_secs(120));
    let run = super_runtime
        .prepare_discovery(
            f.corpus.clone(),
            f.request.clone(),
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap();
    let parent = super_runtime.execute_discovery(run).await.unwrap();
    assert_eq!(parent.choices.len(), 3);
    assert_eq!(parent.choices[0].media_id, f.request.pinned_media_ids[0]);
    assert_eq!(super_provider.calls.lock().unwrap().len(), 2);
    let parent_calls = super_provider.typed_calls.lock().unwrap().clone();
    assert_eq!(parent_calls.len(), 2);
    assert_eq!(
        parent_calls[0].stage,
        ferrex_core::infra::intelligence::DiscoveryGenerationStage::Planning
    );
    assert_eq!(
        parent_calls[1].stage,
        ferrex_core::infra::intelligence::DiscoveryGenerationStage::Selection
    );
    let parent_packet: Value = serde_json::from_str(
        parent_calls[1].messages[1]["content"].as_str().unwrap(),
    )
    .unwrap();
    assert_eq!(parent_packet["target_count_this_round"], 2);
    let seed = parent_packet["initial_candidates"].as_array().unwrap();
    assert_eq!(seed.len(), 4);
    for candidate in seed {
        assert_ne!(
            candidate["evidence"]["media_id"],
            serde_json::to_value(f.request.pinned_media_ids[0]).unwrap()
        );
    }
    for choice in &parent.choices[1..] {
        assert!(seed.iter().any(|candidate| {
            candidate["evidence"]["reference"] == choice.evidence_reference
        }));
    }
    let local_provider = ScriptedProvider::with_profile(
        vec![Step::PickAll, Step::Unavailable],
        "fixture-local",
        "local",
    );
    let local_runtime = local_manager(&pool, local_provider.clone());
    assert!(super_runtime.local_discovery_profile().is_none());
    let operation = f
        .repository
        .operation(&f.corpus, f.request.request_id)
        .await
        .unwrap();
    let request = DiscoveryComparisonRequest {
        request_id: Uuid::new_v4(),
        base_proposal_id: parent.id,
        base_revision: operation.proposal_revision.unwrap(),
        profile: DiscoveryComparisonProfile::Local,
    };
    let run = local_runtime
        .prepare_discovery_comparison(
            f.corpus.clone(),
            request.clone(),
            f.repository.clone(),
            f.access.clone(),
        )
        .await
        .unwrap();
    let compared = local_runtime.execute_discovery(run).await.unwrap();
    assert_eq!(compared.model, "fixture-local");
    assert_eq!(
        serde_json::to_value(&compared.candidates).unwrap(),
        serde_json::to_value(&parent.candidates).unwrap()
    );
    let packet: Value = serde_json::from_str(
        &local_provider.calls.lock().unwrap()[0].messages[1].content,
    )
    .unwrap();
    assert_eq!(packet["target_count"], parent.request.target_count);
    assert_eq!(
        packet["candidates"].as_array().unwrap().len(),
        parent.candidates.len()
    );
    for evidence in &parent.candidates {
        assert!(
            packet["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .any(|candidate| candidate["reference"] == evidence.reference)
        );
    }
    let recovered = f
        .repository
        .operation(&f.corpus, request.request_id)
        .await
        .unwrap();
    let comparison = recovered.comparison.unwrap();
    assert_eq!(comparison.actual_model.as_deref(), Some("fixture-local"));
    assert!(comparison.elapsed_ms.is_some());
    assert!(comparison.usage_known);
    assert_eq!(comparison.provider_requests, 1);
    assert_eq!(
        f.repository
            .lookup_comparison(&f.corpus, &request)
            .await
            .unwrap()
            .unwrap()
            .proposal_id,
        compared.id
    );
    assert!(
        f.repository
            .lookup_request(&f.corpus, &compared.request, false)
            .await
            .is_err()
    );
    // A compared proposal supports the same exact, provider-free creation contract.
    let receipt = ferrex_core::database::repositories::live_collections::LiveCollectionRepository::new(pool.clone()).create_from_proposal(&f.corpus,
        ferrex_core::api::types::live_collections::CreateLiveCollectionFromProposalRequest {
            evidence_revision: None,
            request_id: Uuid::new_v4(), authority: recovered.authority, proposal_id: compared.id,
            proposal_revision: recovered.proposal_revision.unwrap(), reviewed_media_ids: compared.choices.iter().map(|c| c.media_id).collect(),
            rule: recovered.rule, title: "Local comparison accepted explicitly".into(), automatic: false, refresh_interval_minutes: 60,
            pinned_media_ids: vec![], excluded_media_ids: vec![],
        }).await.unwrap();
    assert!(receipt.pinned.is_empty());
    let mut failed = request.clone();
    failed.request_id = Uuid::new_v4();
    let run = local_runtime
        .prepare_discovery_comparison(
            f.corpus.clone(),
            failed.clone(),
            f.repository.clone(),
            f.access.clone(),
        )
        .await
        .unwrap();
    assert!(local_runtime.execute_discovery(run).await.is_err());
    let failed = f
        .repository
        .operation(&f.corpus, failed.request_id)
        .await
        .unwrap();
    assert!(matches!(failed.record.status, ProposalStatus::Failed));
    assert!(!failed.comparison.unwrap().usage_known);
    assert_eq!(super_provider.calls.lock().unwrap().len(), 2);
    assert_eq!(local_provider.calls.lock().unwrap().len(), 2);
    assert!(
        f.repository
            .read(&f.corpus, parent.id)
            .await
            .unwrap()
            .proposal
            .is_some()
    );
    let mut cancelled = request;
    cancelled.request_id = Uuid::new_v4();
    let run = local_runtime
        .prepare_discovery_comparison(
            f.corpus.clone(),
            cancelled.clone(),
            f.repository.clone(),
            f.access.clone(),
        )
        .await
        .unwrap();
    local_runtime.abandon_discovery(run).await.unwrap();
    assert!(matches!(
        f.repository
            .operation(&f.corpus, cancelled.request_id)
            .await
            .unwrap()
            .record
            .status,
        ProposalStatus::Cancelled
    ));
    assert_eq!(local_provider.calls.lock().unwrap().len(), 2);
}

#[path = "semantic_discovery/eligible_coverage.rs"]
mod eligible_coverage;

#[path = "semantic_discovery/citation_annotations.rs"]
mod citation_annotations;

#[path = "semantic_discovery/luna_comparison.rs"]
mod luna_comparison;

#[path = "semantic_discovery/terminal_failure.rs"]
mod terminal_failure;
