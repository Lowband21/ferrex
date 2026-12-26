//! Opt-in acceptance against a chat-only local socket, with an isolated SQLx
//! catalog. No hosted provider, production account, web research or TMDB client.
use super::*;
use ferrex_core::{
    api::types::semantic_discovery::DiscoveryProgressStage,
    infra::intelligence::QwenDiscovery,
};

// Small editorial fixtures. IDs and credits here have meaning only in this DB.
const WORKS: &[(&str, i32, i32, &str, &str)] = &[
    (
        "Die Hard",
        1988,
        132,
        "Action",
        "A cop visits his wife's office Christmas party when thieves seize the building.",
    ),
    (
        "Batman Returns",
        1992,
        126,
        "Action",
        "Gotham lights its Christmas tree as the Penguin and Catwoman wreak havoc.",
    ),
    (
        "Gremlins",
        1984,
        106,
        "Horror",
        "A Christmas gift goes wrong when creatures overrun a small town.",
    ),
    (
        "Kiss Kiss Bang Bang",
        2005,
        103,
        "Crime",
        "An accidental actor and a private eye stumble into a murder case in Los Angeles at Christmas.",
    ),
    (
        "The Long Kiss Goodnight",
        1996,
        121,
        "Action",
        "A schoolteacher with a lost past discovers her lethal skills during the Christmas season.",
    ),
    (
        "The Holiday",
        2006,
        136,
        "Romance",
        "Two women swap homes at Christmas and each finds a new romance.",
    ),
    (
        "Elf",
        2003,
        97,
        "Comedy",
        "An elf visits New York to find his father and restore Christmas cheer.",
    ),
    (
        "The Thing",
        1982,
        109,
        "Horror",
        "At a snowbound Antarctic station, a shapeshifting alien breeds paranoia.",
    ),
    (
        "The Thing",
        2011,
        103,
        "Horror",
        "An Antarctic research team awakens a creature trapped beneath the ice.",
    ),
    (
        "Speed",
        1994,
        116,
        "Action",
        "A cop tries to keep a bus above fifty miles per hour.",
    ),
    (
        "Heat",
        1995,
        170,
        "Crime",
        "A meticulous thief and an equally driven detective face off in Los Angeles.",
    ),
    (
        "Arrival",
        2016,
        116,
        "Science Fiction",
        "A linguist learns to communicate with alien visitors while nations risk war.",
    ),
    (
        "Contact",
        1997,
        150,
        "Science Fiction",
        "A radio astronomer detects a signal from an alien civilization.",
    ),
    (
        "Galaxy Quest",
        1999,
        102,
        "Comedy",
        "Actors from an old science fiction show are asked to save a real alien crew.",
    ),
    (
        "After Yang",
        2021,
        96,
        "Science Fiction",
        "A family explores a quiet android's memories and what it means to be human.",
    ),
    (
        "Perfect Days",
        2023,
        124,
        "Drama",
        "A Tokyo cleaner takes pleasure in books, music and the small rituals of his daily routine.",
    ),
    (
        "My Neighbor Totoro",
        1988,
        86,
        "Animation",
        "Two sisters discover friendly forest spirits while their mother recovers.",
    ),
    (
        "Spirited Away",
        2001,
        125,
        "Animation",
        "A girl must work in a bathhouse for spirits to free her parents.",
    ),
    (
        "The Grand Budapest Hotel",
        2014,
        99,
        "Comedy",
        "A devoted concierge and a lobby boy flee across a pastel European landscape.",
    ),
    (
        "The Royal Tenenbaums",
        2001,
        110,
        "Comedy",
        "An eccentric family of former child prodigies reunites in a New York townhouse.",
    ),
    (
        "Paddington 2",
        2017,
        104,
        "Comedy",
        "A kind bear hopes to buy a book and brings a whole neighborhood together.",
    ),
    (
        "Ocean's Eleven",
        2001,
        116,
        "Crime",
        "An expert crew plans to rob three Las Vegas casinos in a single night.",
    ),
    (
        "Inside Man",
        2006,
        129,
        "Crime",
        "A negotiator faces a fiendishly clever bank heist in New York.",
    ),
    (
        "The Italian Job",
        2003,
        111,
        "Crime",
        "A team of thieves plans a gold heist with tiny getaway cars.",
    ),
    (
        "Jaws",
        1975,
        124,
        "Horror",
        "A police chief and a marine biologist track a shark terrorizing a beach town.",
    ),
];

async fn catalog(pool: &PgPool) -> Fixture {
    populate(pool, 0).await
}

async fn populate(pool: &PgPool, extra: i32) -> Fixture {
    let mut f = fixture(pool, WORKS.len() as i32 + extra).await;
    let now = chrono::Utc::now().timestamp();
    for (i, &(title, year, minutes, genre, overview)) in
        WORKS.iter().enumerate()
    {
        let tmdb = 10_000 + i as i64;
        let id:Uuid=sqlx::query_scalar("UPDATE movie_references SET title=$1 WHERE tmdb_id=$2 AND library_id=$3 RETURNING id")
           .bind(title).bind(tmdb).bind(f.request.library_ids[0].0).fetch_one(pool).await.unwrap();
        let date = format!("{year}-01-01");
        sqlx::query("UPDATE movie_metadata SET title=$1,release_date=$2::text::date,overview=$3,runtime=$4 WHERE movie_id=$5")
           .bind(title).bind(&date).bind(overview).bind(minutes).bind(id).execute(pool).await.unwrap();
        sqlx::query("UPDATE movie_genres SET name=$1 WHERE movie_id=$2")
            .bind(genre)
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
        let crew = match title {
            "The Grand Budapest Hotel" | "The Royal Tenenbaums" => {
                json!([{"id":7,"name":"Wes Anderson","job":"Director","department":"Directing"}])
            }
            "Arrival" => {
                json!([{"id":9,"name":"Denis Villeneuve","job":"Director","department":"Directing"}])
            }
            _ => json!([]),
        };
        let cast = match title {
            "Die Hard" => {
                json!([{"id":8,"name":"Alan Rickman","character":"Hans Gruber","order":1}])
            }
            "Arrival" => {
                json!([{"id":10,"name":"Amy Adams","character":"Louise Banks","order":0}])
            }
            _ => json!([]),
        };
        let lang = if matches!(
            title,
            "My Neighbor Totoro" | "Spirited Away" | "Perfect Days"
        ) {
            "ja"
        } else {
            "en"
        };
        let coverage = [
            "title",
            "genres",
            "overview",
            "release_date",
            "runtime",
            "cast",
            "crew",
            "original_language",
            "production_countries",
        ]
        .map(|field| json!({"field":field,"scope":"movie","fetched_at":now}));
        let data: ferrex_model::details::EnhancedMovieDetails = serde_json::from_value(json!({
            "images":{"posters":[],"backdrops":[],"logos":[],"stills":[]},"external_ids":{},
            "production_countries": if lang=="ja" {json!([{"iso_3166_1":"JP","name":"Japan"}])} else {json!([])},
            "id":tmdb,"title":title,"release_date":date,"runtime":minutes,"overview":overview,"genres":[{"id":1,"name":genre}],"cast":cast,"crew":crew,"original_language":lang,"metadata_coverage":coverage})).unwrap();
        sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('movie',$1,$2,$3,now())")
            .bind(id).bind(tmdb).bind(sqlx::types::Json(data)).execute(pool).await.unwrap();
    }
    // Exercise both the current credit index and older snapshot-only rows.
    sqlx::query("INSERT INTO persons(tmdb_id,name) VALUES(7,'Wes Anderson') ON CONFLICT(tmdb_id) DO NOTHING")
        .execute(pool).await.unwrap();
    sqlx::query("INSERT INTO media_credit_entries(media_kind,media_id,credit_kind,entry_index,person_tmdb_id,person_id,job)
        SELECT 'movie',m.id,'crew',0,p.tmdb_id,p.id,'Director' FROM movie_references m CROSS JOIN persons p
        WHERE m.library_id=$1 AND m.title IN ('The Royal Tenenbaums','The Grand Budapest Hotel') AND p.tmdb_id=7")
        .bind(f.request.library_ids[0].0).execute(pool).await.unwrap();
    f.request.filters = HardFilters::default();
    f.request.reference_media_ids.clear();
    f.request.pinned_media_ids.clear();
    f.request.target_count = 6;
    f.request.pipeline.planner_profile = DiscoveryPipelineProfile::Hosted;
    f.request.pipeline.selector_profile = DiscoveryPipelineProfile::Hosted;
    f.request.pipeline.classifier_enabled = true;
    f
}

fn local_runtime(pool: &PgPool) -> IntelligenceRunManager {
    // Exercise both the local-only policy and the operational lookup
    // decisions with no credential, ledger or outbound search available.
    let flag = std::env::var("FERREX_DISCOVERY_PARALLEL_ENABLED").unwrap();
    let budget =
        std::env::var("FERREX_DISCOVERY_RESEARCH_REQUESTS_PER_OPERATION")
            .unwrap();
    assert!(matches!(
        (flag.as_str(), budget.as_str()),
        ("false", "0") | ("true", "8")
    ));
    for key in [
        "FERREX_DISCOVERY_PARALLEL_API_KEY_FILE",
        "FERREX_DISCOVERY_PARALLEL_LEDGER",
    ] {
        assert!(
            std::env::var_os(key).is_none(),
            "Use an isolated trial environment"
        );
    }
    let qwen = QwenDiscovery::from_env().unwrap();
    IntelligenceRunManager::from_repositories(
        IntelligenceRunManagerConfig {
            enabled: true,
            provider_name: "qwen4".into(),
            default_model: Some(QwenDiscovery::settings().model),
            model_timeout: QwenDiscovery::REQUEST_TIMEOUT,
            total_timeout: Duration::from_secs(180),
            ..Default::default()
        },
        Arc::new(PostgresIntelligenceRepository::new(pool.clone())),
        Arc::new(PostgresQueryRepository::new(pool.clone())),
        ScriptedProvider::new(vec![]),
    )
    .with_discovery_pipeline_provider(Arc::new(qwen))
}

async fn run(
    runtime: &IntelligenceRunManager,
    f: &Fixture,
    label: &str,
    prompt: &str,
    parent: Option<&DiscoveryOperation>,
) -> DiscoveryOperation {
    let (request, context) = if let Some(parent) = parent {
        let (request, context) = f
            .repository
            .prepare_refinement_request(
                &f.corpus,
                DiscoveryRefinementRequest::follow_up(
                    Uuid::new_v4(),
                    parent.record.proposal_id,
                    parent.proposal_revision.clone().unwrap(),
                    prompt.into(),
                ),
            )
            .await
            .unwrap();
        (request, Some(context))
    } else {
        (
            DiscoveryRequest {
                request_id: Uuid::new_v4(),
                prompt: prompt.into(),
                ..f.request.clone()
            },
            None,
        )
    };
    let prepared = runtime
        .prepare_discovery_with_refinement(
            f.corpus.clone(),
            request,
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
            context,
        )
        .await
        .unwrap();
    let id = prepared.proposal_id;
    let result = runtime.execute_discovery(prepared).await;
    let saved = f
        .repository
        .operation_for_proposal(&f.corpus, id)
        .await
        .unwrap();
    let progress = &saved.progress.as_ref().unwrap().snapshot;
    let stages = progress
        .stages
        .iter()
        .map(|s| {
            (
                s.stage,
                s.elapsed_ms,
                s.finished_activities,
                s.failed_activities,
            )
        })
        .collect::<Vec<_>>();
    println!("{label}: stages (ms, completed, failed) {stages:?}");
    let proposal = result.unwrap();
    assert_eq!(saved.record.status, ProposalStatus::Succeeded);
    let persisted = saved.record.proposal.as_ref().unwrap();
    assert_eq!(
        persisted
            .choices
            .iter()
            .map(|c| c.media_id)
            .collect::<Vec<_>>(),
        proposal
            .choices
            .iter()
            .map(|c| c.media_id)
            .collect::<Vec<_>>()
    );
    let plan = proposal.query_plan.unwrap();
    let evaluation = proposal.evaluation.as_ref().unwrap();
    println!(
        "{label}: {} evaluated, {} classified, {:?}",
        evaluation.evaluated_count,
        evaluation.classified_count,
        evaluation.partial_reason
    );
    if !plan.semantic_criteria.is_empty()
        && f.request.pipeline.classifier_enabled
    {
        assert!(
            evaluation.classified_count > 0
                && progress.stages.iter().all(|stage| stage.stage
                    != DiscoveryProgressStage::Evidence
                    || stage.failed_activities == 0),
            "{label}: incomplete candidate judgments"
        );
    }
    println!(
        "{label}: {:?}",
        plan.assumptions
            .iter()
            .map(|a| &a.interpretation)
            .collect::<Vec<_>>()
    );
    println!(
        "{label} picks: {:?}",
        proposal
            .choices
            .iter()
            .map(|c| &c.title)
            .collect::<Vec<_>>()
    );
    saved
}

fn titles(op: &DiscoveryOperation) -> Vec<&str> {
    op.record
        .proposal
        .as_ref()
        .unwrap()
        .choices
        .iter()
        .map(|c| c.title.as_str())
        .collect()
}

/// The legacy union covers every source, but keeps recommending the old
/// year. Only a plan applying the latest change may reach the catalog.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn correction_cannot_append_an_obsolete_version_as_an_alternative(
    pool: PgPool,
) {
    let mut f = catalog(&pool).await;
    f.request.pipeline = DiscoveryPipelineOptions::default();
    let movies = |year: u16, sources: &[usize]| {
        json!({
            "kind":"movie","clause":format!("Features from {year}"),"sources":sources,
            "catalog":[{"quote":year.to_string(),"expression":format!("eq('release_year',{year})")}],
            "story":[],"facts":[]
        })
    };
    let provider = ScriptedProvider::new(vec![
        Step::MediaIntent(json!({"limit":0,"branches":[movies(1994,&[0])]})),
        Step::MediaIntent(
            json!({"limit":0,"branches":[movies(1994,&[0]),movies(2001,&[0,1])]}),
        ),
        Step::MediaIntent(json!({"limit":0,"branches":[movies(2001,&[0,1])]})),
    ]);
    let runtime = manager(&pool, provider, Duration::from_secs(120));
    let op = run(&runtime, &f, "initial", "Movies from 1994", None).await;
    assert_eq!(titles(&op), ["Speed"]);
    let change =
        run(&runtime, &f, "changed", "Make it 2001 instead", Some(&op)).await;
    let mut actual = titles(&change);
    actual.sort_unstable();
    assert_eq!(
        actual,
        ["Ocean's Eleven", "Spirited Away", "The Royal Tenenbaums"]
    );
}

/// A definition can clarify the request once. It cannot become evidence
/// for a particular work or turn into a general-purpose planner tool.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn definition_lookup_is_bounded_and_separate_from_membership(
    pool: PgPool,
) {
    let mut f = catalog(&pool).await;
    f.request.pipeline = DiscoveryPipelineOptions::default();
    let mut clarification = json!({"limit":0,"branches":[{
        "kind":"movie","clause":"Cobalt retrospective","sources":[0],
        "catalog":[],"story":[],"facts":[]
    }]});
    clarification["unfamiliar_term"] = json!("Cobalt retrospective");
    let resolved = json!({"limit":0,"branches":[{
        "kind":"movie","clause":"Films from 1994","sources":[0],
        "catalog":[{"quote":"Cobalt retrospective","expression":"eq('release_year',1994)"}],
        "story":[],"facts":[]
    }]});
    let provider = ScriptedProvider::new(vec![
        Step::MediaIntent(clarification),
        Step::MediaIntent(resolved),
    ]);
    provider
        .research_limit
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
    let op = run(
        &runtime,
        &f,
        "glossary",
        "Films that qualify for the Cobalt retrospective",
        None,
    )
    .await;
    assert_eq!(titles(&op), vec!["Speed"]);
    let proposal = op.record.proposal.unwrap();
    assert!(
        proposal.candidates.iter().all(|c| c
            .details
            .as_ref()
            .unwrap()
            .research_sources
            .is_empty())
    );
    assert_eq!(
        provider
            .researches
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    let calls = provider.typed_calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert!(
        serde_json::to_string(&calls[1].messages)
            .unwrap()
            .contains("Cobalt retrospective covers films from 1994")
    );
    assert!(
        calls[1].response_schema.as_ref().unwrap()["properties"]
            .get("unfamiliar_term")
            .is_none()
    );
}

/// No live provider needed. Check exact name resolution and fail closed on
/// ambiguity before a model could repair the request by dropping the credit.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn direct_interpretation_respects_scope_and_never_guesses_a_namesake(
    pool: PgPool,
) {
    let mut f = catalog(&pool).await;
    f.request.pipeline = DiscoveryPipelineOptions::default();
    let other = fixture(&pool, 2).await;
    let other_library = other.request.library_ids[0].0;
    // Adding a library advances the global corpus revision. Use a current
    // grant before testing the hidden namesake.
    f.corpus = f.access.resolve_corpus(f.owner).await.unwrap();
    sqlx::query("INSERT INTO persons(tmdb_id,name) VALUES(70,'Wes Anderson')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at)
        SELECT 'movie',id,tmdb_id,'{}'::jsonb,now() FROM movie_references WHERE library_id=$1")
        .bind(other_library).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO media_credit_entries(media_kind,media_id,credit_kind,entry_index,person_tmdb_id,person_id,job)
        SELECT 'movie',m.id,'crew',0,p.tmdb_id,p.id,'Director' FROM movie_references m CROSS JOIN persons p
        WHERE m.library_id=$1 AND p.tmdb_id=70").bind(other_library).execute(&pool).await.unwrap();
    let reply = Step::MediaIntent(json!({"limit":0,"branches":[{
        "kind":"movie","clause":"Wes Anderson features","sources":[0],
        "catalog":[{"quote":"directed by Wes Anderson","expression":"credit(person='Wes Anderson',kind='crew',job='Director')"},
            {"quote":"from 1990 through 2020","expression":"premiered(1990,2020)"}],"story":[],"facts":[]
    }]}));
    let provider = ScriptedProvider::new(vec![reply.clone(), reply]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
    f.request.prompt =
        "Movies directed by Wes Anderson from 1990 through 2020".into();
    let op = run(&runtime, &f, "scope", &f.request.prompt, None).await;
    let mut choices = titles(&op);
    choices.sort_unstable();
    assert_eq!(
        choices,
        ["The Grand Budapest Hotel", "The Royal Tenenbaums"]
    );
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)")
        .bind(f.owner).bind(other_library).execute(&pool).await.unwrap();
    f.corpus = f.access.resolve_corpus(f.owner).await.unwrap();
    f.request.library_ids.push(other.request.library_ids[0]);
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
    let result = runtime.execute_discovery(prepared).await;
    assert!(
        matches!(result,Err(ferrex_core::error::MediaError::DiscoveryFailed(ref failure))
        if failure.reason==Some(DiscoveryFailureReason::UnresolvedEntity)),
        "{result:?}"
    );
    let calls = provider.typed_calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert!(calls.iter().all(|c| c.tools.is_empty()));
    assert_eq!(
        provider
            .classifications
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "Requires the local Qwen chat socket and isolated PostgreSQL"]
async fn channel_builder_collection_to_lineup(pool: PgPool) {
    let runtime = local_runtime(&pool);
    check_reviewed_channel(&pool, &runtime).await;
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn channel_builder_private_collection_feeds_snapshot_and_rotation(
    pool: PgPool,
) {
    let provider = ScriptedProvider::new(vec![
        Step::MediaIntent(json!({"step":{
            "kind":"lineup","title":"Movie night","max_entries":3,
            "collection":{"kind":"build_collection","title":"Class of 2001",
                "prompt":"Movies from 2001","target_count":3}
        }})),
        Step::MediaIntent(json!({"limit":0,"branches":[{
            "kind":"movie","clause":"Features from 2001","sources":[0],
            "catalog":[{"quote":"2001","expression":"eq('release_year',2001)"}],
            "story":[],"facts":[]
        }]})),
        Step::MediaIntent(json!({"step":{
            "kind":"personal","title":"On repeat","order":"ordered",
            "sources":[{"idea":{"kind":"saved_collection","title":"Class of 2001"},
                "turn_unit":"titles","turn_size":1,
                "position":"first_episode","progress":"separate","repeat":true,"rotation":"after_turn"}]
        }})),
    ]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
    check_reviewed_channel(&pool, &runtime).await;
    assert!(provider.steps.lock().unwrap().is_empty());
}

async fn check_reviewed_channel(
    pool: &PgPool,
    runtime: &IntelligenceRunManager,
) {
    use ferrex_core::{
        api::types::{
            channels::{builder::*, *},
            live_collections::CreateLiveCollectionFromProposalRequest,
        },
        database::repositories::{
            channels::PostgresChannelRepository,
            live_collections::LiveCollectionRepository,
        },
    };
    let mut f = catalog(pool).await;
    let channels = PostgresChannelRepository::new(pool.clone());
    let collections = LiveCollectionRepository::new(pool.clone());
    let version = Some(COLLECTION_SOURCE_VERSION);
    let idea = ChannelBuildRequest {
        request_id: Uuid::new_v4(),
        prompt: "A one-time lineup of three movies from 2001, then stop."
            .into(),
        answers: vec![],
        use_defaults: false,
    };
    let response = runtime.build_channel(f.owner, &idea).await.unwrap();
    assert!(response.valid_for(&idea));
    let ChannelSuggestion::Lineup {
        title,
        max_entries,
        collection:
            SourceIdea::BuildCollection {
                title: collection_title,
                prompt,
                target_count,
            },
    } = response.suggestion
    else {
        panic!("expected a new collection for a lineup")
    };
    assert_eq!(max_entries, 3);
    f.request.target_count = usize::from(target_count.unwrap_or(max_entries));
    assert_eq!(f.request.target_count, 3);

    let op = run(runtime, &f, "channel-source", &prompt, None).await;
    let proposal = op.record.proposal.as_ref().unwrap();
    assert_eq!(proposal.choices.len(), 3);
    let mut actual = titles(&op);
    actual.sort_unstable();
    assert_eq!(
        actual,
        ["Ocean's Eleven", "Spirited Away", "The Royal Tenenbaums"]
    );

    // The viewer removes a pick and keeps the other two in the reviewed order.
    let reviewed: Vec<_> = proposal
        .choices
        .iter()
        .skip(1)
        .map(|p| p.media_id)
        .collect();
    let receipt = collections
        .create_from_proposal(
            &f.corpus,
            CreateLiveCollectionFromProposalRequest {
                request_id: Uuid::new_v4(),
                authority: op.authority.clone(),
                proposal_id: op.record.proposal_id,
                proposal_revision: op.proposal_revision.unwrap(),
                evidence_revision: proposal
                    .evaluation
                    .as_ref()
                    .map(|e| e.revision.clone()),
                reviewed_media_ids: reviewed.clone(),
                rule: op.rule,
                title: collection_title.clone(),
                refresh_interval_minutes: 60,
                automatic: false,
                pinned_media_ids: vec![],
                excluded_media_ids: vec![],
            },
        )
        .await
        .unwrap();
    assert!(receipt.collection_available);
    let collection_id = receipt.collection_id;
    let private: bool = sqlx::query_scalar("SELECT visibility='private' AND owner_user_id=$2 FROM collection_definitions WHERE id=$1")
        .bind(collection_id.0).bind(f.owner).fetch_one(pool).await.unwrap();
    assert!(private);
    let preview = channels
        .collection_preview(
            f.owner,
            CollectionChannelPreviewRequest {
                title,
                collection_id,
                policy: ChannelPolicy {
                    max_entries,
                    ..Default::default()
                },
            },
            version,
        )
        .await
        .unwrap();
    assert_eq!(
        preview
            .entries
            .iter()
            .map(|e| e.media_id)
            .collect::<Vec<_>>(),
        reviewed
    );
    assert!(
        channels
            .list_qualified(f.owner, version)
            .await
            .unwrap()
            .is_empty()
    );

    let saved = channels
        .save_qualified(
            f.owner,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::new_v4(),
            },
            version,
        )
        .await
        .unwrap();
    assert_eq!(
        saved.preview.request.source,
        ChannelSource::Collection { collection_id }
    );
    assert_eq!(
        collections
            .state(f.owner, collection_id)
            .await
            .unwrap()
            .members,
        reviewed
    );
    assert_eq!(
        channels.list_qualified(f.owner, version).await.unwrap()[0].id,
        saved.id
    );

    // A second channel can refer to the saved collection by name. Check
    // that the scheduler actually forecasts the reviewed picks using the
    // independent progress and replay settings, without starting playback.
    let replay = ChannelBuildRequest {
        request_id: Uuid::new_v4(),
        prompt: format!(
            "Keep looping my saved collection \"{collection_title}\" from the beginning, one movie at a time. Keep library progress separate."
        ),
        answers: vec![],
        use_defaults: false,
    };
    let ChannelSuggestion::Personal {
        title,
        source_order,
        turn_length,
        sources,
    } = runtime
        .build_channel(f.owner, &replay)
        .await
        .unwrap()
        .suggestion
    else {
        panic!("expected an ongoing schedule for the saved collection")
    };
    let [source] = sources.as_slice() else {
        panic!("expected the saved collection alone")
    };
    assert!(matches!(&source.idea, SourceIdea::SavedCollection { title }
        if title == &collection_title));
    assert_eq!(turn_length, TurnLength::OneItem);
    assert_eq!(source.progress_policy, ChannelProgressPolicy::Independent);
    assert_eq!(source.independent_start, Some(IndependentStart::Beginning));
    assert_eq!(source.caught_up, CaughtUpBehavior::Repeat);
    let preview = channels
        .personal_preview(
            f.owner,
            PersonalChannelPreviewRequest {
                channel_id: None,
                expected_definition_revision: None,
                draft: PersonalChannelDraft {
                    title,
                    source_order,
                    turn_length,
                    sources: vec![SourceEntry {
                        source_id: Uuid::new_v4(),
                        source: PersonalChannelSource::Collection {
                            collection_id,
                        },
                        collection_processing: source.collection_processing,
                        progress_policy: source.progress_policy,
                        independent_start: source.independent_start,
                        caught_up: source.caught_up,
                    }],
                },
            },
            ChannelNegotiation {
                personal_channels_version: Some(PERSONAL_CHANNELS_VERSION),
                collection_source_version: version,
            },
        )
        .await
        .unwrap();
    let turns = &preview.forecast.turns;
    assert!(turns.len() >= 2);
    for (turn, id) in turns.iter().zip(&reviewed) {
        assert_eq!(turn.items.len(), 1);
        assert_eq!(turn.items[0].media_id, *id);
        assert_eq!(turn.progress_policy, ChannelProgressPolicy::Independent);
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "Requires the local Qwen chat socket and isolated PostgreSQL"]
async fn setting_and_revision(pool: PgPool) {
    let f = catalog(&pool).await;
    let runtime = local_runtime(&pool);
    let op=run(&runtime,&f,"setting","It's December but I don't want the cozy stuff. Movies set at Christmas where the main plot is something else, like a heist or a monster on the loose.",None).await;
    let picks = titles(&op);
    assert!(picks.len() >= 3);
    assert!(picks.iter().all(|t| matches!(
        *t,
        "Gremlins"
            | "Die Hard"
            | "Batman Returns"
            | "Kiss Kiss Bang Bang"
            | "The Long Kiss Goodnight"
    )));
    let next = run(
        &runtime,
        &f,
        "revision",
        "Only ones from the 90s this time, skip horror.",
        Some(&op),
    )
    .await;
    let revised = titles(&next);
    assert!(
        !revised.is_empty()
            && revised.iter().all(|t| matches!(
                *t,
                "Batman Returns" | "The Long Kiss Goodnight"
            ))
    );
    assert_eq!(next.rule.steering.len(), 1);
    let replaced = run(
        &runtime,
        &f,
        "replace",
        "Actually change that decade to the 1980s. Keep the other requirements.",
        Some(&next),
    ).await;
    assert_eq!(replaced.rule.steering.len(), 2);
    assert_eq!(titles(&replaced), vec!["Die Hard"]);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "Requires the local Qwen chat socket and isolated PostgreSQL"]
async fn filters_and_credits(pool: PgPool) {
    let f = catalog(&pool).await;
    let runtime = local_runtime(&pool);
    for (label, prompt, expected) in [
        (
            "language",
            "Japanese animated films shorter than 100 minutes",
            vec!["My Neighbor Totoro"],
        ),
        (
            "credit",
            "Show me movies directed by Wes Anderson since 2010",
            vec!["The Grand Budapest Hotel"],
        ),
        (
            "mixed",
            "Films by Wes Anderson or science fiction movies starring Amy Adams",
            vec![
                "Arrival",
                "The Grand Budapest Hotel",
                "The Royal Tenenbaums",
            ],
        ),
        ("role", "Anything featuring Amy Adams?", vec!["Arrival"]),
        (
            "empty",
            "Movies from the 1930s shorter than one hour",
            vec![],
        ),
        (
            "remake",
            "Horror movies from the 1980s, but nothing from 1984",
            vec!["The Thing"],
        ),
    ] {
        let op = run(&runtime, &f, label, prompt, None).await;
        let mut picks = titles(&op);
        picks.sort_unstable();
        assert_eq!(picks, expected, "{label}");
        if label == "mixed" {
            // These films match by different credits. An otherwise matching
            // TV title must not leak through either side of the saved rule.
            use ferrex_core::query::expression::{QueryField, QueryValue};
            let proposal = op.record.proposal.as_ref().unwrap();
            let logic = proposal
                .query_plan
                .as_ref()
                .unwrap()
                .logic
                .as_ref()
                .unwrap();
            let ids = proposal
                .choices
                .iter()
                .map(|c| c.media_id)
                .collect::<Vec<_>>();
            let evidence = f
                .repository
                .query_repository()
                .query_metadata_for_ids(&f.corpus, &ids)
                .await
                .unwrap();
            assert_eq!(evidence.len(), ids.len());
            for (_, mut metadata) in evidence {
                assert!(logic.has_supported_deterministic_branch(&metadata));
                metadata.known(
                    QueryField::MediaKind,
                    vec![QueryValue::Text("series".into())],
                );
                for credit in &mut metadata.credits {
                    credit.scope = ferrex_core::query::expression::CreditScope::SeriesAggregate;
                }
                assert!(
                    !logic.has_supported_deterministic_branch(&metadata),
                    "film-only request included a series"
                );
            }
        }
        if label == "remake" {
            let proposal = op.record.proposal.as_ref().unwrap();
            let work = proposal
                .candidates
                .iter()
                .find(|row| {
                    row.metadata.media_id == proposal.choices[0].media_id
                })
                .unwrap();
            assert_eq!(work.metadata.year, Some(1982));
        }
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "Requires the local Qwen chat socket and isolated PostgreSQL"]
async fn mood_and_comparison(pool: PgPool) {
    let f = catalog(&pool).await;
    let runtime = local_runtime(&pool);
    let op=run(&runtime,&f,"comparison","Something in the vein of Arrival. First contact and communication, please. I'm more interested in ideas than battles.",None).await;
    let picks = titles(&op);
    assert!(picks.contains(&"Contact"));
    // A comparison is not an exact genre predicate. Even the first
    // contact comedy in this catalog should have been considered.
    assert_eq!(
        op.record
            .proposal
            .as_ref()
            .unwrap()
            .evaluation
            .as_ref()
            .unwrap()
            .evaluated_count,
        WORKS.len()
    );
    assert!(!picks.contains(&"Speed") && !picks.contains(&"The Thing"));
    let op=run(&runtime,&f,"mood","Long week. Pick two movies that feel like a gentle hug. Zero scares, please.",None).await;
    let picks = titles(&op);
    assert_eq!(picks.len(), 2);
    assert!(
        !picks.iter().any(|t| matches!(
            *t,
            "Jaws" | "The Thing" | "Gremlins" | "Die Hard"
        ))
    );
    let op=run(&runtime,&f,"focus","in the mood for a clever heist. a team with a plan. no christmas stuff",None).await;
    let picks = titles(&op);
    assert!(picks.contains(&"Ocean's Eleven") && !picks.contains(&"Die Hard"));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "Requires the local Qwen chat socket and isolated PostgreSQL"]
async fn series_dates_and_mixed_kinds(pool: PgPool) {
    let mut f = catalog(&pool).await;
    let tv = LibraryId(Uuid::new_v4());
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'TV shelf','tvshows',ARRAY['/tmp'])").bind(tv.0).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)").bind(f.owner).bind(tv.0).execute(&pool).await.unwrap();
    let now = chrono::Utc::now().timestamp();
    for (tmdb, title, start, end) in [
        (9000i64, "The X-Files", "1993-09-10", "2018-03-21"),
        (9001, "Breaking Bad", "2008-01-20", "2013-09-29"),
        (9002, "The Wire", "2002-06-02", "2008-03-09"),
    ] {
        let id = Uuid::new_v4();
        let season = Uuid::new_v4();
        let episode = Uuid::new_v4();
        let file = Uuid::new_v4();
        sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,$3,$4)").bind(id).bind(tv.0).bind(tmdb).bind(title).execute(&pool).await.unwrap();
        let poster = Uuid::new_v4();
        sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'poster',$2,$3,'series',600,900,0,0)")
            .bind(poster).bind(format!("/{id}.jpg")).bind(id).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO series_metadata(series_id,tmdb_id,name,first_air_date,last_air_date,primary_poster_image_id) VALUES($1,$2,$3,$4::text::date,$5::text::date,$6)")
            .bind(id).bind(tmdb).bind(title).bind(start).bind(end).bind(poster).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,1,$3,$4)").bind(season).bind(id).bind(tmdb).bind(tv.0).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,is_available) VALUES($1,$2,$3,'episode',$4,'episode.mkv',100,true)").bind(file).bind(tv.0).bind(episode).bind(format!("/tmp/{file}.mkv")).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,1,$5)").bind(episode).bind(id).bind(season).bind(file).bind(tmdb).execute(&pool).await.unwrap();
        let data:ferrex_model::details::EnhancedSeriesDetails = serde_json::from_value(json!({
            "id":tmdb,"name":title,"first_air_date":start,"last_air_date":end,
            "images":{"posters":[],"backdrops":[],"logos":[],"stills":[]},"external_ids":{},"cast":[],"crew":[],
            "metadata_coverage":[{"field":"series_dates","scope":"series","fetched_at":now}]
        })).unwrap();
        sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('series',$1,$2,$3,now())")
            .bind(id).bind(tmdb).bind(sqlx::types::Json(data)).execute(&pool).await.unwrap();
    }
    f.corpus = f.access.resolve_corpus(f.owner).await.unwrap();
    f.request.library_ids.push(tv);
    let runtime = local_runtime(&pool);
    let op = run(
        &runtime,
        &f,
        "series",
        "TV series that premiered between 2000 and 2005",
        None,
    )
    .await;
    assert_eq!(titles(&op), vec!["The Wire"]);
    let op = run(
        &runtime,
        &f,
        "branches",
        "Movies with Alan Rickman or TV series that premiered in 2008",
        None,
    )
    .await;
    let mut picks = titles(&op);
    picks.sort_unstable();
    assert_eq!(picks, vec!["Breaking Bad", "Die Hard"]);
    let op = run(
        &runtime,
        &f,
        "negation",
        "No TV series, just movies with Alan Rickman",
        None,
    )
    .await;
    assert_eq!(titles(&op), vec!["Die Hard"]);
}

/// A plain follow-up can narrow an exact request without turning it
/// into a judgment call. The input locale need not be the film language.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "Requires the local Qwen chat socket and isolated PostgreSQL"]
async fn exact_revision(pool: PgPool) {
    let f = catalog(&pool).await;
    let runtime = local_runtime(&pool);
    let op = run(
        &runtime,
        &f,
        "spanish",
        "Películas de ciencia ficción desde 1990",
        None,
    )
    .await;
    let mut choices = titles(&op);
    choices.sort_unstable();
    assert_eq!(choices, ["After Yang", "Arrival", "Contact"]);
    let next = run(
        &runtime,
        &f,
        "shorter",
        "Solo las de menos de dos horas.",
        Some(&op),
    )
    .await;
    let mut revised = titles(&next);
    revised.sort_unstable();
    assert_eq!(revised, ["After Yang", "Arrival"]);
    assert_eq!(
        next.record
            .proposal
            .unwrap()
            .evaluation
            .unwrap()
            .classified_count,
        0
    );
}

/// Stress recall beyond a window. Many near misses use the right setting,
/// while most relevant catalog blurbs omit it entirely.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "Requires the local Qwen chat socket and isolated PostgreSQL"]
async fn beyond_one_window(pool: PgPool) {
    let f = populate(&pool, 120).await;
    let library = f.request.library_ids[0].0;
    for (title, overview) in [
        (
            "Die Hard",
            "A visiting police officer confronts armed thieves in a Los Angeles skyscraper.",
        ),
        (
            "Batman Returns",
            "The Penguin enters city politics in Gotham, while a cat burglar takes revenge.",
        ),
        (
            "Gremlins",
            "A boy breaks the rules for looking after a strange pet and his town pays the price.",
        ),
        (
            "The Long Kiss Goodnight",
            "A teacher with amnesia discovers her lethal skills after a car accident.",
        ),
    ] {
        sqlx::query("UPDATE movie_metadata SET overview=$1 WHERE title=$2 AND library_id=$3")
            .bind(overview).bind(title).bind(library).execute(&pool).await.unwrap();
        sqlx::query("UPDATE media_metadata_snapshots SET payload=jsonb_set(payload,'{overview}',to_jsonb($1::text)) WHERE media_kind='movie' AND media_id IN (SELECT id FROM movie_references WHERE library_id=$2 AND title=$3)")
            .bind(overview).bind(library).bind(title).execute(&pool).await.unwrap();
    }
    let start = 10000 + WORKS.len() as i64;
    sqlx::query("UPDATE movie_references SET title='The Christmas Wedding ' || tmdb_id WHERE library_id=$1 AND tmdb_id>=$2")
        .bind(library).bind(start).execute(&pool).await.unwrap();
    sqlx::query("UPDATE movie_metadata SET title='The Christmas Wedding ' || tmdb_id,
        overview=CASE WHEN tmdb_id%2=0 THEN 'A holiday romance rekindles at a Christmas party in a snowy mountain lodge.'
        ELSE 'Two rivals fall in love while organizing a small town Christmas wedding.' END
        WHERE library_id=$1 AND tmdb_id>=$2").bind(library).bind(start).execute(&pool).await.unwrap();
    // Give the decoys complete genre coverage. Their sole catalog genre
    // is Drama. A negative genre predicate must still let them through
    // to challenge both the classifier and selector on the actual story.
    sqlx::query(r#"INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at)
        SELECT 'movie',m.id,m.tmdb_id,jsonb_build_object(
            'id',m.tmdb_id,'title',m.title,'overview',m.overview,
            'genres',jsonb_build_array(jsonb_build_object('id',18,'name','Drama')),
            'metadata_coverage',jsonb_build_array(jsonb_build_object('field','genres','scope','movie','fetched_at',$3::bigint))
        ),now() FROM (SELECT movie_id AS id,tmdb_id,title,overview FROM movie_metadata
                      WHERE library_id=$1 AND tmdb_id>=$2) m"#)
        .bind(library).bind(start).bind(chrono::Utc::now().timestamp()).execute(&pool).await.unwrap();
    let runtime = local_runtime(&pool);
    let op=run(&runtime,&f,"wide","Christmas is just the backdrop, as in Die Hard. Suggest movies where the trouble would still be interesting in July. No festive romances or traditional family specials.",None).await;
    let picks = titles(&op);
    let proposal = op.record.proposal.as_ref().unwrap();
    let evaluation = proposal.evaluation.as_ref().unwrap();
    assert_eq!(evaluation.evaluated_count, 96);
    assert_eq!(evaluation.classified_count, 96);
    assert!(picks.len() >= 3, "insufficient recall: {picks:?}");
    assert!(picks.iter().all(|t| matches!(
        *t,
        "Gremlins"
            | "Die Hard"
            | "Batman Returns"
            | "Kiss Kiss Bang Bang"
            | "The Long Kiss Goodnight"
    )));
}
