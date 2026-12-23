use super::*;
use ferrex_core::{
    database::repository_ports::query::QueryRepository,
    query::{
        expression::*,
        types::{MediaQuery, Pagination},
    },
};
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn shared_expression_authorization_pagination_and_unknown_negation(
    pool: PgPool,
) {
    let f = fixture(&pool, 35).await;
    let hidden = fixture(&pool, 3).await;
    let rows: Vec<(Uuid, i64, String)> = sqlx::query_as(
        "SELECT id,tmdb_id,title FROM movie_references ORDER BY title",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    for (id, tmdb_id, title) in &rows {
        let data = json!({"id":tmdb_id,"title":title,"release_date":"1985-01-01","keywords":[{"id":tmdb_id,"name":format!("Keyword {tmdb_id}")}],"crew":[{"id":7,"name":"A Director","job":"Director","department":"Directing"},{"id":8,"name":"A Producer","job":"Producer","department":"Production"}],"metadata_coverage":[{"field":"title","scope":"movie","fetched_at":chrono::Utc::now().timestamp()},{"field":"release_date","scope":"movie","fetched_at":chrono::Utc::now().timestamp()},{"field":"crew","scope":"movie","fetched_at":chrono::Utc::now().timestamp()}]});
        sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('movie',$1,$2,$3,now())").bind(id).bind(tmdb_id).bind(data).execute(&pool).await.unwrap();
    }
    let repo = PostgresQueryRepository::new(pool.clone());
    let people = repo
        .lookup_query_entities(&f.corpus, QueryEntityKind::Person, "A Director")
        .await
        .unwrap();
    assert_eq!(people.entities.len(), 1);
    assert_eq!(people.entities[0].id, 7);
    assert!(people.missing_metadata);
    let keywords = repo
        .lookup_query_entities(&f.corpus, QueryEntityKind::Keyword, "Keyword")
        .await
        .unwrap();
    assert_eq!(keywords.entities.len(), 24);
    assert!(keywords.truncated);
    assert!(!keywords.complete);

    let expression=compile_builder("era(1980,1989) and credit(person=7,kind='crew',job='Director') and not credit(person=7,kind='crew',job='Producer')").unwrap();
    let query = MediaQuery {
        expression: Some(expression.clone()),
        pagination: Pagination {
            offset: 0,
            limit: 100,
        },
        ..Default::default()
    };
    assert!(
        repo.query_media(&query).await.is_err(),
        "unversioned manual query must reject AST"
    );
    let all = repo
        .query_media_authorized(&query, &f.corpus)
        .await
        .unwrap();
    assert_eq!(
        all.len(),
        35,
        "all qualifying matches survive the default count"
    );
    let page = repo
        .query_media_authorized(
            &MediaQuery {
                pagination: Pagination {
                    offset: 12,
                    limit: 9,
                },
                ..query.clone()
            },
            &f.corpus,
        )
        .await
        .unwrap();
    assert_eq!(
        page.iter().map(|v| v.id).collect::<Vec<_>>(),
        all[12..21].iter().map(|v| v.id).collect::<Vec<_>>()
    );
    let ids: Vec<_> = all.iter().map(|v| v.id).collect();
    let projected = repo.query_metadata_for_ids(&f.corpus, &ids).await.unwrap();
    assert_eq!(projected.len(), 35);
    assert!(
        projected
            .iter()
            .all(|(_, m)| expression.evaluate(m).truth == TruthValue::True),
        "Discover and library evaluate identical metadata and expression"
    );
    let hidden_id = hidden.request.pinned_media_ids[0];
    assert!(
        repo.query_metadata_for_ids(&f.corpus, &[hidden_id])
            .await
            .unwrap()
            .is_empty()
    );
    let unknown = repo
        .query_media_authorized(
            &MediaQuery {
                expression: Some(
                    compile_builder("not eq('keyword','war')").unwrap(),
                ),
                ..query.clone()
            },
            &f.corpus,
        )
        .await
        .unwrap();
    assert!(
        unknown.is_empty(),
        "unfetched keyword absence cannot satisfy NOT"
    );
    let mut tx = pool.begin().await.unwrap();
    let exact=ferrex_core::database::repositories::query_expression::query_metadata_for_ids_in_connection(&mut tx,&f.corpus,&ids[..2]).await.unwrap();
    assert_eq!(exact.len(), 2);
    tx.rollback().await.unwrap();
    sqlx::query("UPDATE media_files SET is_available=false WHERE media_id=$1")
        .bind(ids[0].as_uuid())
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        repo.query_metadata_for_ids(&f.corpus, &ids[..1])
            .await
            .unwrap()
            .is_empty(),
        "availability fencing applies during revalidation"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn existing_apply_clear_path_matches_discovery_for_movies_and_series(
    pool: PgPool,
) {
    use ferrex_core::{
        api::types::{FilterIndicesRequest, ScalarRange},
        database::{
            repositories::indices::PostgresIndicesRepository,
            repository_ports::indices::IndicesRepository,
        },
        query::types::MediaTypeFilter,
    };
    let f = fixture(&pool, 12).await;
    let now = chrono::Utc::now().timestamp();
    let movie_library = f.request.library_ids[0];
    let movie_rows:Vec<(Uuid,i64,String)>=sqlx::query_as("SELECT id,tmdb_id,title FROM movie_references WHERE library_id=$1 ORDER BY lower(title),id").bind(movie_library.0).fetch_all(&pool).await.unwrap();
    for (id, tmdb, title) in &movie_rows {
        sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('movie',$1,$2,$3,now())").bind(id).bind(tmdb).bind(json!({"title":title,"release_date":"1984-01-01","metadata_coverage":[{"field":"release_date","scope":"movie","fetched_at":now}]})).execute(&pool).await.unwrap();
    }
    let repo = PostgresIndicesRepository::new(pool.clone());
    repo.rebuild_movie_sort_positions(movie_library)
        .await
        .unwrap();
    let spec = FilterIndicesRequest {
        media_type: Some(MediaTypeFilter::Movie),
        content_ratings: Vec::new(),
        genres: vec![],
        year_range: Some(ScalarRange::new(1980, 1989)),
        rating_range: None,
        resolution_range: None,
        watch_status: None,
        search: None,
        sort: None,
        order: None,
    };
    let selected = repo
        .fetch_filtered_indices_authorized(
            &f.corpus,
            movie_library,
            MediaTypeFilter::Movie,
            &spec,
        )
        .await
        .unwrap();
    assert_eq!(selected, (0..12).collect::<Vec<_>>());
    let tv = LibraryId(Uuid::new_v4());
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'series query fixture','tvshows',ARRAY['/tmp'])").bind(tv.0).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)").bind(f.owner).bind(tv.0).execute(&pool).await.unwrap();
    let mut series_ids = vec![];
    for (n, start, end) in [
        (0, "1978-01-01", Some("1983-01-01")),
        (1, "1991-01-01", Some("1995-01-01")),
        (2, "1985-01-01", None),
    ] {
        let id = Uuid::new_v4();
        let season = Uuid::new_v4();
        let episode = Uuid::new_v4();
        let file = Uuid::new_v4();
        let tmdb = 9000i64 + n;
        series_ids.push(MediaID::Series(ferrex_model::SeriesID(id)));
        sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,$3,$4)").bind(id).bind(tv.0).bind(tmdb).bind(format!("Series {n}")).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,1,$3,$4)").bind(season).bind(id).bind(tmdb).bind(tv.0).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,is_available) VALUES($1,$2,$3,'episode',$4,'episode.mkv',100,true)").bind(file).bind(tv.0).bind(episode).bind(format!("/tmp/{file}.mkv")).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,1,$5)").bind(episode).bind(id).bind(season).bind(file).bind(tmdb).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('series',$1,$2,$3,now())").bind(id).bind(tmdb).bind(json!({"name":format!("Series {n}"),"first_air_date":start,"last_air_date":end,"metadata_coverage":[{"field":"series_dates","scope":"series","fetched_at":now}]})).execute(&pool).await.unwrap();
    }
    // The client canonical series index retains entries without local episodes.
    // Availability filters membership, never the meaning of returned positions.
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,9999,'A series with no episodes')")
        .bind(Uuid::new_v4()).bind(tv.0).execute(&pool).await.unwrap();
    let corpus = f.access.resolve_corpus(f.owner).await.unwrap();
    let spec = FilterIndicesRequest {
        media_type: Some(MediaTypeFilter::Series),
        ..spec
    };
    let selected = repo
        .fetch_filtered_indices_authorized(
            &corpus,
            tv,
            MediaTypeFilter::Series,
            &spec,
        )
        .await
        .unwrap();
    assert_eq!(
        selected,
        vec![1, 3],
        "series overlap includes original run and a verified premiere inside era"
    );
    let query = PostgresQueryRepository::new(pool.clone());
    let metadata = query
        .query_metadata_for_ids(&corpus, &series_ids)
        .await
        .unwrap();
    let expected: Vec<_> = series_ids
        .iter()
        .enumerate()
        .filter(|(_, id)| {
            metadata.iter().any(|(actual, m)| {
                actual == *id
                    && era_expression(1980, 1989).evaluate(m).truth
                        == TruthValue::True
            })
        })
        .map(|(i, _)| i as u32 + 1)
        .collect();
    assert_eq!(selected, expected);
    let clear = FilterIndicesRequest {
        year_range: None,
        ..spec
    };
    assert_eq!(
        repo.fetch_filtered_indices_authorized(
            &corpus,
            tv,
            MediaTypeFilter::Series,
            &clear
        )
        .await
        .unwrap(),
        vec![1, 2, 3]
    );
    assert!(
        repo.fetch_filtered_indices_authorized(
            &f.corpus,
            tv,
            MediaTypeFilter::Series,
            &clear
        )
        .await
        .unwrap()
        .is_empty(),
        "captured authority cannot widen to later grants"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reviewed_v2_save_preserves_35_members_and_fences_rich_metadata(
    pool: PgPool,
) {
    use ferrex_core::{
        api::types::live_collections::CreateLiveCollectionFromProposalRequest,
        application::lab_selection::canonical_hash,
        database::repositories::{
            live_collections::LiveCollectionRepository,
            semantic_discovery::EvaluatedCandidate,
        },
        query::discovery_logic::*,
    };
    let mut f = fixture(&pool, 36).await;
    f.request.prompt =
        "Verified director films or personally reviewed serious roles".into();
    f.request.filters = HardFilters::default();
    f.request.pinned_media_ids.clear();
    f.request.reference_media_ids.clear();
    let provider = ScriptedProvider::new(vec![]);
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
    let rows: Vec<(Uuid, i64, String)> = sqlx::query_as(
        "SELECT id,tmdb_id,title FROM movie_references ORDER BY title,id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let now = chrono::Utc::now().timestamp();
    for (index, (id, tmdb, title)) in rows.iter().enumerate() {
        let director = if index == 34 { 8 } else { 7 };
        let mut payload = json!({"id":tmdb,"title":title,"cast":[],"crew":[],"images":{"posters":[],"backdrops":[],"logos":[],"stills":[]},"external_ids":{}});
        if index != 35 {
            payload["crew"] = json!([{"id":director,"name":"Director","job":"Director","department":"Directing"}]);
            payload["metadata_coverage"] =
                json!([{"field":"crew","scope":"movie","fetched_at":now}]);
        }
        let details: ferrex_model::EnhancedMovieDetails =
            serde_json::from_value(payload).unwrap();
        let payload = serde_json::to_value(details).unwrap();
        sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('movie',$1,$2,$3,now())")
            .bind(id).bind(tmdb).bind(payload).execute(&pool).await.unwrap();
    }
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
                id: "other_director".into(),
                expression: compile_builder(
                    "credit(person=8,kind='crew',job='Director')",
                )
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
                        DiscoveryPlanExpression::Filter {
                            id: "other_director".into(),
                        },
                        DiscoveryPlanExpression::Criterion {
                            id: "serious".into(),
                        },
                    ],
                },
            ],
        },
        clause_mappings: vec![
            DiscoveryClauseMapping {
                clause: "Verified director films".into(),
                filter_ids: vec!["director".into()],
                criterion_ids: vec![],
            },
            DiscoveryClauseMapping {
                clause: "Personally reviewed serious roles".into(),
                filter_ids: vec!["other_director".into()],
                criterion_ids: vec!["serious".into()],
            },
        ],
        classification_disposition: DiscoveryClassificationDisposition::Mixed,
    };
    let plan = DiscoveryQueryPlan {
        version: 2,
        logic: Some(logic),
        explicit_filters: Default::default(),
        hard_filters: Default::default(),
        semantic_criteria: vec![DiscoverySemanticCriterion {
            research_recipe: None,
            id: "serious".into(),
            question: "Is the performance serious?".into(),
            scope: "This exact movie performance".into(),
            positive_criteria: vec!["Sustained dramatic performance".into()],
            ..Default::default()
        }],
        assumptions: vec![],
        recognized_clauses: vec![],
        conflicts: vec![],
    };
    plan.logic
        .as_ref()
        .unwrap()
        .validate(&plan.semantic_criteria)
        .unwrap();
    let plan_revision = f
        .repository
        .begin_evaluation(prepared.proposal_id, &plan)
        .await
        .unwrap();
    let window = f
        .repository
        .corpus_window(&f.corpus, &f.request.library_ids, None, false)
        .await
        .unwrap();
    let ids: Vec<_> = window
        .iter()
        .map(|item| item.evidence.metadata.media_id)
        .collect();
    let metadata = PostgresQueryRepository::new(pool.clone())
        .query_metadata_for_ids(&f.corpus, &ids)
        .await
        .unwrap();
    let mut evidence = Vec::new();
    for item in window {
        let mut item = item.evidence;
        let mut rich = metadata
            .iter()
            .find(|(id, _)| *id == item.metadata.media_id)
            .unwrap()
            .1
            .clone();
        rich.fields.remove(&QueryField::WatchStatus);
        let evaluated = plan
            .logic
            .as_ref()
            .unwrap()
            .evaluate(&rich, &Default::default());
        item.details = Some(DiscoveryEvidenceDetails {
            version: 2,
            structured_metadata: Some(rich),
            deterministic_match: evaluated.deterministic_match,
            ..Default::default()
        });
        let candidate = EvaluatedCandidate {
            evidence_hash: canonical_hash(&item).unwrap(),
            evidence: item.clone(),
            judgment: None,
            judgment_history: vec![],
            lexical_rank: 0,
            inspected: false,
            selected: false,
            uncertain: !evaluated.deterministic_match,
            rank: 0,
        };
        f.repository
            .store_evaluated(prepared.proposal_id, &candidate)
            .await
            .unwrap();
        evidence.push(item);
    }
    assert_eq!(
        evidence
            .iter()
            .filter(|item| !item.details.as_ref().unwrap().deterministic_match)
            .count(),
        2
    );
    let all_ids = ids;
    let ids: Vec<_> = evidence
        .iter()
        .filter(|item| {
            plan.logic
                .as_ref()
                .unwrap()
                .has_supported_deterministic_branch(
                    item.details
                        .as_ref()
                        .unwrap()
                        .structured_metadata
                        .as_ref()
                        .unwrap(),
                )
        })
        .map(|item| item.metadata.media_id)
        .collect();
    assert_eq!(ids.len(), 35);
    let unknown_id = *all_ids.iter().find(|id| !ids.contains(id)).unwrap();
    let snapshot = f
        .repository
        .finalize_evaluation(
            prepared.proposal_id,
            plan_revision,
            true,
            None,
            &[],
        )
        .await
        .unwrap();
    let proposal = DiscoveryProposal {
        selection_contract_version: None,
        eligibility: None,
        query_plan: Some(plan),
        evaluation: Some(snapshot.clone()),
        id: prepared.proposal_id,
        run_id: prepared.run_id,
        owner_id: f.owner,
        server_id: f.corpus.server_id(),
        policy_revision: f.corpus.policy_revision(),
        corpus_revision: f.corpus.corpus_revision(),
        request: f.request.clone(),
        candidates: vec![],
        reference_context: vec![],
        choices: vec![],
        coverage: DiscoveryCoverage {
            scanned_works: 36,
            eligible_works: 35,
            candidate_works: 36,
            complete: true,
        },
        notices: vec![],
        model: "fixture/no-model".into(),
    };
    f.repository
        .finish(proposal.id, Some(&proposal), None, false)
        .await
        .unwrap();
    let operation = f
        .repository
        .operation_for_proposal(&f.corpus, proposal.id)
        .await
        .unwrap();
    let request = CreateLiveCollectionFromProposalRequest {
        request_id: Uuid::new_v4(),
        authority: operation.authority,
        proposal_id: proposal.id,
        proposal_revision: operation.proposal_revision.unwrap(),
        evidence_revision: Some(snapshot.revision.clone()),
        reviewed_media_ids: ids.clone(),
        rule: operation.rule,
        title: "Thirty-five explicitly reviewed works".into(),
        refresh_interval_minutes: 60,
        automatic: false,
        pinned_media_ids: vec![ids[0]],
        excluded_media_ids: vec![],
    };
    let considered = f
        .repository
        .considered_page(
            &f.corpus,
            proposal.id,
            DiscoveryConsideredPageRequest {
                cursor: None,
                page_size: 48,
                sort: DiscoveryConsideredSort::Title,
            },
        )
        .await
        .unwrap();
    assert_eq!(considered.items.len(), 36);
    assert!(
        considered
            .items
            .iter()
            .any(|item| item.media_id == unknown_id && item.uncertain)
    );
    let collections = LiveCollectionRepository::new(pool.clone());
    let receipt = collections
        .create_from_proposal(&f.corpus, request.clone())
        .await
        .unwrap();
    assert_eq!(receipt.members, ids);
    assert_eq!(receipt.pinned, vec![ids[0]]);
    assert_eq!(
        collections
            .state(f.owner, receipt.collection_id)
            .await
            .unwrap()
            .members,
        ids
    );

    let mut unsupported = request.clone();
    unsupported.request_id = Uuid::new_v4();
    unsupported.reviewed_media_ids.push(unknown_id);
    let error = collections
        .create_from_proposal(&f.corpus, unsupported)
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("complete deterministic query branch"),
        "{error}"
    );

    // Interruption after persisted evaluation remains reviewable. Only an
    // authorized read finalizes/signs progress; an active run cannot be saved.
    let mut progress = proposal.clone();
    progress.evaluation = None;
    progress.coverage.complete = false;
    for status in ["running", "failed", "cancelled"] {
        sqlx::query("UPDATE semantic_discovery_runs SET status=$2,proposal=$3 WHERE id=$1")
            .bind(proposal.id).bind(status).bind(serde_json::to_value(&progress).unwrap())
            .execute(&pool).await.unwrap();
        let recovered = f
            .repository
            .operation_for_proposal(&f.corpus, proposal.id)
            .await
            .unwrap();
        let mut reviewed = request.clone();
        reviewed.request_id = Uuid::new_v4();
        reviewed.proposal_revision = recovered.proposal_revision.unwrap();
        reviewed.rule = recovered.rule;
        if status == "running" {
            assert!(
                collections
                    .create_from_proposal(&f.corpus, reviewed)
                    .await
                    .is_err()
            );
        } else {
            let recovered = recovered.record.proposal.unwrap();
            assert!(!recovered.evaluation.as_ref().unwrap().complete);
            reviewed.evidence_revision =
                Some(recovered.evaluation.unwrap().revision);
            let saved = collections
                .create_from_proposal(&f.corpus, reviewed)
                .await
                .unwrap();
            assert_eq!(saved.members, ids);
        }
    }
    progress.query_plan = None;
    sqlx::query("UPDATE semantic_discovery_runs SET status='failed',proposal=$2 WHERE id=$1")
        .bind(proposal.id).bind(serde_json::to_value(&progress).unwrap()).execute(&pool).await.unwrap();
    let historical = f
        .repository
        .operation_for_proposal(&f.corpus, proposal.id)
        .await
        .unwrap();
    let mut unsigned = request.clone();
    unsigned.request_id = Uuid::new_v4();
    unsigned.proposal_revision = historical.proposal_revision.unwrap();
    unsigned.rule = historical.rule;
    assert!(
        collections
            .create_from_proposal(&f.corpus, unsigned)
            .await
            .is_err()
    );
    sqlx::query("UPDATE semantic_discovery_runs SET status='succeeded',proposal=$2 WHERE id=$1")
        .bind(proposal.id).bind(serde_json::to_value(&proposal).unwrap()).execute(&pool).await.unwrap();

    // Rich snapshots must remain fenced until the Save transaction commits.
    let mut tx = pool.begin().await.unwrap();
    f.repository
        .revalidate_reviewed_in_transaction(
            &mut tx,
            &f.corpus,
            &proposal,
            &ids,
            Some(&snapshot.revision),
        )
        .await
        .unwrap();
    let mut writer = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL lock_timeout='30ms'")
        .execute(&mut *writer)
        .await
        .unwrap();
    assert!(sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||'{\"keywords\":[]}'::jsonb WHERE media_id=$1")
        .bind(ids[0].as_uuid()).execute(&mut *writer).await.is_err());
    writer.rollback().await.unwrap();
    tx.rollback().await.unwrap();

    // An unrelated rich fact still invalidates the evidence revision; historical
    // title/year/genre hashes cannot detect this change.
    sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||'{\"keywords\":[{\"id\":456,\"name\":\"New fact\"}]}'::jsonb WHERE media_id=$1")
        .bind(ids[0].as_uuid()).execute(&pool).await.unwrap();
    let mut changed = request.clone();
    changed.request_id = Uuid::new_v4();
    let error = collections
        .create_from_proposal(&f.corpus, changed)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("structured metadata"), "{error}");
    assert_eq!(
        collections
            .state(f.owner, receipt.collection_id)
            .await
            .unwrap()
            .members,
        ids
    );
    assert!(
        provider.calls.lock().unwrap().is_empty(),
        "Save and review must never invoke a model"
    );

    // A newly evaluated refinement may improve rich metadata. Its parent
    // remains immutable and cannot itself be saved or compared as current.
    let mut tx = pool.begin().await.unwrap();
    assert_eq!(
        f.repository
            .revalidate_reviewed_for_refinement_in_transaction(
                &mut tx,
                &f.corpus,
                &proposal,
                &ids,
                Some(&snapshot.revision),
            )
            .await
            .unwrap()
            .len(),
        35
    );
    assert!(
        f.repository
            .revalidate_reviewed_in_transaction(
                &mut tx,
                &f.corpus,
                &proposal,
                &ids,
                Some(&snapshot.revision),
            )
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();

    // Current account authority is checked even when a prior corpus handle
    // still contains the old library grant.
    sqlx::query("DELETE FROM account_library_grants WHERE account_id=$1")
        .bind(f.owner)
        .execute(&pool)
        .await
        .unwrap();
    let mut unauthorized = request;
    unauthorized.request_id = Uuid::new_v4();
    assert!(
        collections
            .create_from_proposal(&f.corpus, unauthorized)
            .await
            .is_err()
    );
}
