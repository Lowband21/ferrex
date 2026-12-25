use ferrex_core::{api::types::search::*, query::types::SearchField};
use ferrex_player_api::testing::stubs::TestApiService;
use ferrex_player_foundation::domain::DomainTask;
use ferrex_player_search::{
    SearchMessage, SearchService, SearchState,
    types::SearchRequestIdentity,
    update::{self, SearchUpdateContext},
};
use std::sync::Arc;
use uuid::Uuid;

struct Context {
    state: SearchState,
    service: Arc<SearchService>,
    scope: String,
}
impl SearchUpdateContext for Context {
    type AppMessage = SearchMessage;
    fn search_state(&self) -> &SearchState {
        &self.state
    }
    fn search_state_mut(&mut self) -> &mut SearchState {
        &mut self.state
    }
    fn search_service(&self) -> Arc<SearchService> {
        self.service.clone()
    }
    fn search_message(message: SearchMessage) -> SearchMessage {
        message
    }
    fn search_scope(&self) -> String {
        self.scope.clone()
    }
}
fn identity(context: &Context) -> SearchRequestIdentity {
    SearchRequestIdentity {
        generation: context.state.generation,
        scope: context.scope.clone(),
        query: context.state.query.clone(),
        fields: context.state.search_fields.clone(),
        library_id: context.state.library_id,
        fuzzy: context.state.fuzzy_matching,
        filters_identity: format!("{:?}", context.state.filters),
    }
}
fn api_page(next_cursor: Option<String>) -> GlobalSearchResponse {
    let id = Uuid::new_v4();
    let library = Uuid::new_v4();
    let media=serde_json::from_value(serde_json::json!({"Movie": {"id":id,"library_id":library,"tmdb_id":1,"title":"Signal","endpoint":"/stream/signal","file":{"id":Uuid::new_v4(),"media_id":{"Movie":id},"path":"/tmp/signal.mkv","filename":"signal.mkv","size":10,"discovered_at":"2024-01-01T00:00:00Z","created_at":"2024-01-01T00:00:00Z","library_id":library},"details":{"id":1,"title":"Signal","images":{"posters":[],"backdrops":[],"logos":[],"stills":[]},"cast":[],"crew":[],"external_ids":{}}}})).unwrap();
    GlobalSearchResponse {
        groups: vec![GlobalSearchGroup {
            id: format!("movie:{id}"),
            card: GlobalSearchCard {
                id: format!("movie:{id}"),
                media_id: ferrex_model::MediaID::Movie(ferrex_model::MovieID(
                    id,
                )),
                library_id: ferrex_model::LibraryId(library),
                title: "Signal".into(),
                subtitle: Some("Movie".into()),
                year: Some(2024),
                poster_iid: None,
                poster_path: None,
                media,
            },
            primary_match: Some(GlobalSearchMatch {
                tier: GlobalSearchMatchTier::Exact,
                field: SearchField::Title,
                label: "Title match".into(),
            }),
            episodes: Vec::new(),
            total_matching_episodes: 0,
        }],
        total_groups: 2,
        next_cursor,
        policy_revision: 1,
        group_type: Some(GlobalSearchGroupType::Movie),
    }
}

fn series_page() -> GlobalSearchResponse {
    let mut page = api_page(None);
    page.group_type = Some(GlobalSearchGroupType::Series);
    page.total_groups = 1;
    let group = &mut page.groups[0];
    let id = *group.card.media_id.as_uuid();
    group.id = format!("series:{id}");
    group.card.id.clone_from(&group.id);
    group.card.media_id =
        ferrex_model::MediaID::Series(ferrex_model::SeriesID(id));
    group.card.title = "Signal series".into();
    group.card.media = serde_json::from_value(serde_json::json!({"Series": {
        "id": id, "library_id": group.card.library_id, "tmdb_id": 1, "title": "Signal series", "endpoint": "/series/signal",
        "details": {"id": 1, "name": "Signal series", "images": {"posters": [], "backdrops": [], "logos": [], "stills": []},
            "cast": [], "crew": [], "external_ids": {}}
    }})).unwrap();
    page
}

#[tokio::test]
async fn match_sections_follow_group_evidence_without_reordering_cards() {
    use ferrex_player_search::presentation::{
        SearchResultSection as Section, title_highlights,
    };
    let mut page = api_page(None);
    page.groups[0].card.title = "The Terminator".into();
    let mut credit = api_page(None).groups.remove(0);
    credit.primary_match = Some(GlobalSearchMatch {
        tier: GlobalSearchMatchTier::Exact,
        field: SearchField::Cast,
        label: "Cast: Terminator Jones".into(),
    });
    let mut similar = api_page(None).groups.remove(0);
    similar.primary_match.as_mut().unwrap().tier =
        GlobalSearchMatchTier::StrongFuzzy;
    let mut anchor = series_page().groups.remove(0);
    anchor.primary_match = None;
    anchor.episodes.push(GlobalSearchEpisode {
        card: api_page(None).groups.remove(0).card,
        matched: GlobalSearchMatch {
            tier: GlobalSearchMatchTier::Prefix,
            field: SearchField::Title,
            label: "Title match".into(),
        },
    });
    page.groups.extend([anchor, credit, similar]);
    let ids: Vec<_> =
        page.groups.iter().map(|group| group.id.clone()).collect();
    let api = Arc::new(TestApiService::default());
    api.set_global_search_response(page);
    let result = SearchService::new(Some(api), None)
        .search_page("termi", &[SearchField::All], None, 20, None)
        .await
        .unwrap();
    assert_eq!(
        result
            .results
            .iter()
            .filter(|row| !row.is_episode_match)
            .map(|row| row.group_id.clone())
            .collect::<Vec<_>>(),
        ids
    );
    assert_eq!(
        result
            .results
            .iter()
            .map(|row| row.search_match.unwrap().section)
            .collect::<Vec<_>>(),
        [
            Section::Titles,
            Section::Titles,
            Section::Titles,
            Section::People,
            Section::SimilarTitles
        ]
    );
    assert_eq!(
        result
            .results
            .iter()
            .map(|row| row.search_match.unwrap().highlight_title)
            .collect::<Vec<_>>(),
        [true, false, true, false, false]
    );
    assert_eq!(title_highlights("The Terminator", "termi"), [4..9]);
    assert_eq!(
        title_highlights("The Terminator", "the terminator"),
        [4..14]
    );
    assert!(title_highlights("Été 20", "été 2").is_empty());
    assert_eq!(title_highlights("Été 2", "été 2"), [0..5, 6..7]);
    assert!(title_highlights("The Terminator", "the matrix").is_empty());
    assert!(title_highlights("Interminable", "termi").is_empty());
    assert_eq!(title_highlights("Amélie", "amelie"), [0..7]);
    assert_eq!(title_highlights("Ame\u{301}lie", "ame"), [0..5]);
    assert_eq!(title_highlights("İstanbul", "ist"), [0..4]);
    assert!(title_highlights("ガラス", "カラス").is_empty());
    assert!(title_highlights("Model A20", "model a2").is_empty());
    let mut alias = result.results[0].clone();
    alias.title = "Spirited Away".into();
    alias.match_label = "Exact · Original title: 千と千尋の神隠し".into();
    assert_eq!(
        alias.visible_match_evidence(),
        Some("Original title: 千と千尋の神隠し")
    );
    assert!(title_highlights(&alias.title, "千と千尋の神隠し").is_empty());
}

#[tokio::test]
async fn viewport_prefetch_keeps_position_retries_explicitly_and_rejects_duplicate_pages()
 {
    let api = Arc::new(TestApiService::default());
    let mut first = api_page(Some("next".into()));
    first.total_groups = 3;
    api.set_global_search_response(first);
    let mut context = Context {
        state: SearchState::default(),
        service: Arc::new(SearchService::new(Some(api.clone()), None)),
        scope: "account-A".into(),
    };
    context.state.query = "Signal".into();
    context.state.presentation = ferrex_player_search::SearchPresentation::Page;
    let DomainTask::Future(first) =
        update::update(&mut context, SearchMessage::ExecuteSearch).task
    else {
        panic!()
    };
    update::update(&mut context, first.await);
    context.state.selected_index = Some(0);
    let viewport =
        |state: &SearchState, near_end| SearchMessage::ResultsViewport {
            generation: state.generation,
            cursor: state.next_cursor.clone(),
            offset: 317.0,
            near_end,
        };
    let far = viewport(&context.state, false);
    assert!(matches!(
        update::update(&mut context, far).task,
        DomainTask::None
    ));
    let near = viewport(&context.state, true);
    let stale = near.clone();
    api.fail_next_global_search("offline");
    let DomainTask::Future(page) = update::update(&mut context, near).task
    else {
        panic!("near-end should prefetch")
    };
    assert!(matches!(
        update::update(&mut context, stale).task,
        DomainTask::None
    ));
    update::update(&mut context, page.await);
    assert_eq!(context.state.results.len(), 1);
    assert_eq!(context.state.selected_index, Some(0));
    assert_eq!(context.state.window_scroll_offset, 317.0);
    let retry = viewport(&context.state, true);
    assert!(
        matches!(update::update(&mut context, retry).task, DomainTask::None),
        "scrolling never retries a failed page"
    );
    let mut accepted = api_page(Some("last".into()));
    accepted.total_groups = 3;
    api.set_global_search_response(accepted.clone());
    let DomainTask::Future(page) =
        update::update(&mut context, SearchMessage::LoadMore).task
    else {
        panic!()
    };
    update::update(&mut context, page.await);
    assert_eq!(context.state.results.len(), 2);
    assert_eq!(context.state.selected_index, Some(0));
    assert_eq!(context.state.window_scroll_offset, 317.0);
    assert!(context.state.error.is_none());
    let near = viewport(&context.state, true);
    let DomainTask::Future(page) = update::update(&mut context, near).task
    else {
        panic!()
    };
    api.set_global_search_response(accepted);
    update::update(&mut context, page.await);
    assert_eq!(
        context.state.results.len(),
        2,
        "duplicate/looping pages cannot append"
    );
    assert!(context.state.error.is_some());
    assert_eq!(
        api.global_search_requests()
            .iter()
            .map(|r| r.cursor.as_deref())
            .collect::<Vec<_>>(),
        [None, Some("next"), Some("next"), Some("last")]
    );
}

/// Lets the message ask the server, and takes the answer in.
async fn asks(context: &mut Context, message: SearchMessage) {
    let DomainTask::Future(answer) = update::update(context, message).task
    else {
        panic!("the server is not asked");
    };
    update::update(context, answer.await);
}

/// A search that found three titles, of which the first is there.
async fn first_of_three(api: &Arc<TestApiService>) -> Context {
    let mut page = api_page(Some("next".into()));
    page.total_groups = 3;
    api.set_global_search_response(page);
    let mut context = Context {
        state: SearchState::default(),
        service: Arc::new(SearchService::new(Some(api.clone()), None)),
        scope: "account-A".into(),
    };
    context.state.query = "Signal".into();
    asks(&mut context, SearchMessage::ExecuteSearch).await;
    assert_eq!(context.state.results.len(), 1);
    context
}

#[tokio::test]
async fn a_failure_says_whether_the_search_or_only_a_page_did_not_get_through()
{
    use ferrex_player_search::types::Attempt;
    let api = Arc::new(TestApiService::default());
    let mut context = first_of_three(&api).await;
    api.fail_next_global_search("offline");
    asks(&mut context, SearchMessage::LoadMore).await;
    assert!(context.state.lacks_page());
    assert_eq!(context.state.next_cursor.as_deref(), Some("next"));

    // The same words again, over titles that have more pages.
    api.fail_next_global_search("offline");
    asks(&mut context, SearchMessage::ExecuteSearch).await;
    assert!(context.state.error.is_some());
    assert_eq!(context.state.failed, Attempt::Search);
    assert!(!context.state.lacks_page());
    assert_eq!(context.state.results.len(), 1);
}

#[tokio::test]
async fn results_that_changed_meanwhile_can_only_be_searched_again() {
    use ferrex_player_search::types::{Attempt, SearchMediaTab};
    for refused in [None, Some(409), Some(400)] {
        let api = Arc::new(TestApiService::default());
        let mut context = first_of_three(&api).await;
        match refused {
            Some(status) => api.refuse_next_global_search(status),
            // Another number of titles than before.
            None => api.set_global_search_response(api_page(None)),
        }
        asks(&mut context, SearchMessage::LoadMore).await;
        assert!(context.state.error.is_some(), "{refused:?}");
        assert_eq!(context.state.failed, Attempt::Search, "{refused:?}");
        assert_eq!(context.state.results.len(), 1, "the titles stay");
        assert!(
            context.state.next_cursor.is_none(),
            "{refused:?}: that page would fail every time"
        );

        // The other kind of titles and back is no way around it either.
        api.set_global_search_response(series_page());
        let series = SearchMessage::SetMediaTab(SearchMediaTab::Series);
        asks(&mut context, series).await;
        api.set_global_search_response(api_page(None));
        let movies = SearchMessage::SetMediaTab(SearchMediaTab::Movies);
        asks(&mut context, movies).await;
        assert_eq!(context.state.total_results, 2, "{refused:?}");
        assert!(context.state.error.is_none());
    }
    // Any other answer may be another one the next time.
    let api = Arc::new(TestApiService::default());
    let mut context = first_of_three(&api).await;
    api.refuse_next_global_search(503);
    asks(&mut context, SearchMessage::LoadMore).await;
    assert!(context.state.lacks_page());
}

#[tokio::test]
async fn media_tabs_fetch_scoped_pages_and_restore_their_own_results_and_position()
 {
    use ferrex_player_search::types::SearchMediaTab;
    let api = Arc::new(TestApiService::default());
    let mut movies = api_page(Some("movies-next".into()));
    movies.total_groups = 200;
    api.set_global_search_response(movies);
    let mut context = Context {
        state: SearchState::default(),
        service: Arc::new(SearchService::new(Some(api.clone()), None)),
        scope: "account-A".into(),
    };
    context.state.query = "Signal".into();
    context.state.filters.genres = vec!["Mystery".into()];
    let DomainTask::Future(task) =
        update::update(&mut context, SearchMessage::ExecuteSearch).task
    else {
        panic!("first movie page");
    };
    update::update(&mut context, task.await);
    let movie_id = context.state.results[0].group_id.clone();
    assert_eq!(
        context.state.tab_result_count(SearchMediaTab::Movies),
        Some(200)
    );
    assert_eq!(context.state.tab_result_count(SearchMediaTab::Series), None);
    context.state.window_scroll_offset = 317.0;
    context.state.selected_index = Some(0);
    context
        .state
        .card_scroll_offsets
        .insert(movie_id.clone(), 51.0);

    api.set_global_search_response(series_page());
    let DomainTask::Future(task) = update::update(
        &mut context,
        SearchMessage::SetMediaTab(SearchMediaTab::Series),
    )
    .task
    else {
        panic!("series needs its own first page");
    };
    let series_request = identity(&context);
    assert!(context.state.results.is_empty());
    update::update(&mut context, task.await);
    assert_eq!(context.state.results[0].title, "Signal series");
    assert_eq!(context.state.total_results, 1);
    assert!(context.state.next_cursor.is_none());
    context.state.window_scroll_offset = 83.0;
    let requests = api.global_search_requests();
    assert_eq!(requests[0].group_type, Some(GlobalSearchGroupType::Movie));
    assert_eq!(requests[1].group_type, Some(GlobalSearchGroupType::Series));
    assert!(
        requests[1].cursor.is_none(),
        "movie cursor cannot cross tabs"
    );
    assert_eq!(requests[1].filters.genres, ["Mystery"]);
    assert!(
        requests[1].filters.media_type.is_none(),
        "parent tab does not exclude matching episodes"
    );

    let result = update::update(
        &mut context,
        SearchMessage::SetMediaTab(SearchMediaTab::Movies),
    );
    assert!(matches!(result.task, DomainTask::None));
    assert_eq!(context.state.results[0].group_id, movie_id);
    assert_eq!(context.state.next_cursor.as_deref(), Some("movies-next"));
    assert_eq!(context.state.window_scroll_offset, 317.0);
    assert_eq!(context.state.selected_index, Some(0));
    assert_eq!(context.state.card_scroll_offsets[&movie_id], 51.0);
    update::update(
        &mut context,
        SearchMessage::SearchError {
            identity: series_request,
            error: "late series error".into(),
        },
    );
    assert!(context.state.error.is_none());
    update::update(
        &mut context,
        SearchMessage::SetMediaTab(SearchMediaTab::Series),
    );
    assert_eq!(context.state.window_scroll_offset, 83.0);
    assert_eq!(api.global_search_requests().len(), 2);

    context.scope = "account-B".into();
    let DomainTask::Future(_) = update::update(
        &mut context,
        SearchMessage::SetMediaTab(SearchMediaTab::Movies),
    )
    .task
    else {
        panic!("account change invalidates retained pages");
    };
    assert!(context.state.results.is_empty());
    update::update(&mut context, SearchMessage::UpdateQuery("Arrival".into()));
    assert_eq!(context.state.tab_result_count(SearchMediaTab::Series), None);
}

#[tokio::test]
async fn late_tab_page_cannot_replace_the_returned_tab_and_scope_failures_are_visible()
 {
    use ferrex_player_search::types::SearchMediaTab;
    let api = Arc::new(TestApiService::default());
    api.set_global_search_response(api_page(None));
    let mut context = Context {
        state: SearchState::default(),
        service: Arc::new(SearchService::new(Some(api.clone()), None)),
        scope: "account-A".into(),
    };
    context.state.query = "Signal".into();
    let DomainTask::Future(task) =
        update::update(&mut context, SearchMessage::ExecuteSearch).task
    else {
        panic!();
    };
    update::update(&mut context, task.await);
    let DomainTask::Future(old) = update::update(
        &mut context,
        SearchMessage::SetMediaTab(SearchMediaTab::Series),
    )
    .task
    else {
        panic!();
    };
    api.set_global_search_response(series_page());
    let old_response = old.await;
    update::update(
        &mut context,
        SearchMessage::SetMediaTab(SearchMediaTab::Movies),
    );
    update::update(&mut context, old_response);
    assert_eq!(context.state.results[0].title, "Signal");
    assert_eq!(context.state.media_tab, SearchMediaTab::Movies);
    // A server returning a mixed/default page cannot silently recreate the bug.
    api.set_global_search_response(api_page(None));
    let DomainTask::Future(task) = update::update(
        &mut context,
        SearchMessage::SetMediaTab(SearchMediaTab::Series),
    )
    .task
    else {
        panic!();
    };
    update::update(&mut context, task.await);
    assert!(
        context
            .state
            .error
            .as_deref()
            .unwrap()
            .contains("selected result type")
    );
    assert!(context.state.results.is_empty());
}

#[test]
fn discovery_preserves_order_and_unhydrated_last_choice() {
    use ferrex_core::api::types::semantic_discovery::*;
    let card = api_page(None).groups.remove(0).card;
    let missing =
        ferrex_model::MediaID::Movie(ferrex_model::MovieID(Uuid::new_v4()));
    let mut proposal = DiscoveryProposal {
        query_plan: None,
        evaluation: None,
        eligibility: None,
        selection_contract_version: Some(2),
        id: Uuid::new_v4(),
        run_id: Uuid::new_v4(),
        owner_id: Uuid::new_v4(),
        server_id: Uuid::new_v4(),
        policy_revision: 1,
        corpus_revision: 1,
        request: DiscoveryRequest {
            pipeline: Default::default(),
            request_id: Uuid::new_v4(),
            prompt: "A quiet science fiction evening".into(),
            library_ids: vec![],
            filters: Default::default(),
            reference_media_ids: vec![],
            pinned_media_ids: vec![],
            target_count: 8,
            use_watch_history: false,
            language: None,
        },
        candidates: vec![],
        reference_context: vec![],
        coverage: Default::default(),
        notices: vec![],
        model: NEMOTRON_MODEL.into(),
        choices: vec![
            DiscoveryChoice {
                selection_rationale: Some(DiscoverySelectionRationale {
        caveat: None,
        basis: Vec::new(),
        evidence_handles: Vec::new(),
                    version: DISCOVERY_SELECTION_RATIONALE_VERSION,
                    text: "Its quieter search for a signal fits this reflective science-fiction evening.".into(),
                }),
                uncertain: None,
                media_id: card.media_id,
                title: card.title.clone(),
                evidence_reference: "first".into(),
                facts: vec!["2024".into()],
                interpretation: "A grounded suggestion".into(),
                card: Some(card),
            },
            DiscoveryChoice {
                selection_rationale: None,
                uncertain: None,
                media_id: missing,
                title: "Returned without a card".into(),
                evidence_reference: "last".into(),
                facts: vec!["Catalog fact".into()],
                interpretation: "Retain this result for inspection".into(),
                card: None,
            },
        ],
    };
    let rows = SearchService::discovery_results(&proposal);
    assert_eq!(rows.len(), proposal.choices.len());
    assert_eq!(rows[0].title, "Signal");
    assert!(rows[0].media_ref.is_some());
    assert_eq!(rows[1].group_id, missing.as_uuid().to_string());
    assert_eq!(rows[1].title, "Returned without a card");
    assert!(rows[1].media_ref.is_none());
    assert_eq!(rows[1].discovery_facts, ["Catalog fact"]);
    assert_eq!(
        rows[1].discovery_interpretation.as_deref(),
        Some("Retain this result for inspection")
    );
    for version in [None, Some(1), Some(2), Some(3), Some(99), Some(u32::MAX)] {
        proposal.selection_contract_version = version;
        let retained = serde_json::to_vec(&proposal).unwrap();
        let projected = SearchService::discovery_results(&proposal);
        assert_eq!(
            projected
                .iter()
                .map(|row| &row.group_id)
                .collect::<Vec<_>>(),
            rows.iter().map(|row| &row.group_id).collect::<Vec<_>>()
        );
        assert_eq!(projected[1].discovery_facts, rows[1].discovery_facts);
        assert_eq!(
            projected[1].discovery_interpretation.is_some(),
            version == Some(2)
        );
        assert_eq!(
            projected[0].discovery_selection_rationale.is_some(),
            version == Some(2)
        );
        assert_eq!(
            serde_json::to_vec(&proposal).unwrap(),
            retained,
            "Projection must not rewrite history"
        );
    }
    proposal.selection_contract_version = Some(3);
    proposal.query_plan = Some(DiscoveryQueryPlan {
        logic: None,
        version: 1,
        explicit_filters: Default::default(),
        hard_filters: Default::default(),
        semantic_criteria: vec![],
        assumptions: vec![],
        recognized_clauses: vec![],
        conflicts: vec![],
    });
    proposal.evaluation = Some(DiscoveryEvaluationSnapshot {
        version: 1,
        revision: "evaluated-v1".into(),
        query_plan_revision: "plan-v1".into(),
        evaluated_count: 300,
        classified_count: 300,
        inspected_count: 35,
        complete: true,
        partial_reason: None,
    });
    let mut state = SearchState::default();
    state.discovery = Some(proposal.clone());
    assert!(state.supports_discovery_explanations());
    assert!(state.discovery_explanation_notice().is_none());
    let parent_row = SearchService::discovery_results(&proposal).remove(0);
    assert_eq!(
        state.selection_rationale(&parent_row),
        Some(
            "Its quieter search for a signal fits this reflective science-fiction evening."
        )
    );
    // Version 2 plans use the same signed selection/evidence contracts. After
    // restoration they must retain the final model's reason and catalog facts.
    for (plan_version, visible) in [(1, true), (2, true), (99, false)] {
        proposal.query_plan.as_mut().unwrap().version = plan_version;
        let restored: DiscoveryProposal =
            serde_json::from_slice(&serde_json::to_vec(&proposal).unwrap())
                .unwrap();
        let projected = SearchService::discovery_results(&restored);
        state.discovery = Some(restored);
        assert_eq!(state.supports_discovery_explanations(), visible);
        assert_eq!(state.selection_rationale(&projected[0]).is_some(), visible);
        assert_eq!(projected[1].discovery_interpretation.is_some(), visible);
        assert_eq!(projected[1].discovery_facts, rows[1].discovery_facts);
        assert_eq!(projected.len(), rows.len());
    }
    proposal.selection_contract_version = Some(4);
    proposal.query_plan.as_mut().unwrap().version = 3;
    proposal.evaluation.as_mut().unwrap().version = 2;
    let retained_v4 = serde_json::to_vec(&proposal).unwrap();
    state.discovery = Some(proposal.clone());
    assert!(state.supports_discovery_explanations());
    assert!(
        SearchService::discovery_results(&proposal)[0]
            .discovery_selection_rationale
            .is_some()
    );
    assert_eq!(serde_json::to_vec(&proposal).unwrap(), retained_v4);
    let mut recall = proposal.clone();
    recall.selection_contract_version = Some(5);
    recall.query_plan.as_mut().unwrap().version = 4;
    let rationale = recall.choices[0].selection_rationale.as_mut().unwrap();
    rationale.version = 2;
    rationale.basis = vec![DiscoveryRationaleBasis::ModelKnowledge];
    rationale.caveat =
        Some("The fit is partly based on general film knowledge.".into());
    let mut recall_rows = SearchService::discovery_results(&recall);
    state.discovery = Some(recall.clone());
    assert!(state.supports_discovery_explanations());
    assert_eq!(
        state.selection_caveat(&recall_rows[0]),
        Some("The fit is partly based on general film knowledge.")
    );
    recall_rows[0]
        .discovery_selection_rationale
        .as_mut()
        .unwrap()
        .caveat = Some("Stale parent caveat".into());
    assert!(state.selection_rationale(&recall_rows[0]).is_none());
    recall.evaluation = None;
    state.discovery = Some(recall);
    assert!(
        state.supports_discovery_explanations(),
        "A new-contract checkpoint can show model annotations before evaluation finalization"
    );
    proposal.evaluation.as_mut().unwrap().version = 1;
    state.discovery = Some(proposal.clone());
    assert!(!state.supports_discovery_explanations());
    proposal.selection_contract_version = Some(3);
    proposal.query_plan.as_mut().unwrap().version = 2;
    // Restored row data cannot supply an old reason for the same identity in a
    // changed child snapshot, or bypass an unsupported rationale version.
    proposal.choices[0]
        .selection_rationale
        .as_mut()
        .unwrap()
        .text =
        "The unresolved signal makes this the more mysterious choice.".into();
    state.discovery = Some(proposal.clone());
    assert!(state.selection_rationale(&parent_row).is_none());
    let child_row = SearchService::discovery_results(&proposal).remove(0);
    assert_eq!(
        state.selection_rationale(&child_row),
        Some("The unresolved signal makes this the more mysterious choice.")
    );
    for (version, text, visible) in [
        (99, "Future interpretation".into(), false),
        (1, " ".into(), false),
        (1, "é".repeat(DISCOVERY_SELECTION_RATIONALE_MAX_CHARS), true),
        (
            1,
            "é".repeat(DISCOVERY_SELECTION_RATIONALE_MAX_CHARS + 1),
            false,
        ),
    ] {
        proposal.choices[0].selection_rationale =
            Some(DiscoverySelectionRationale {
                caveat: None,
                basis: Vec::new(),
                evidence_handles: Vec::new(),
                version,
                text,
            });
        let retained = serde_json::to_vec(&proposal).unwrap();
        state.discovery = Some(proposal.clone());
        assert!(state.selection_rationale(&child_row).is_none());
        let projected = SearchService::discovery_results(&proposal);
        assert_eq!(state.selection_rationale(&projected[0]).is_some(), visible);
        assert_eq!(projected.len(), rows.len());
        assert_eq!(serde_json::to_vec(&proposal).unwrap(), retained);
    }
    assert!(
        SearchService::discovery_results(&proposal)[1]
            .discovery_interpretation
            .is_some()
    );
    proposal.evaluation.as_mut().unwrap().version = 99;
    state.discovery = Some(proposal.clone());
    assert!(!state.supports_discovery_explanations());
    assert!(state.discovery_explanation_notice().is_some());
    assert!(
        SearchService::discovery_results(&proposal)[1]
            .discovery_interpretation
            .is_none()
    );
}
#[test]
fn late_success_and_error_cannot_cross_a_b_a_or_scope_changes() {
    let mut context = Context {
        state: SearchState::default(),
        service: Arc::new(SearchService::new(None, None)),
        scope: "server/account-A".into(),
    };
    update::update(&mut context, SearchMessage::UpdateQuery("A".into()));
    let old = identity(&context);
    update::update(&mut context, SearchMessage::UpdateQuery("B".into()));
    update::update(&mut context, SearchMessage::UpdateQuery("A".into()));
    context.state.is_searching = true;
    update::update(
        &mut context,
        SearchMessage::ResultsReceived {
            identity: old.clone(),
            results: Vec::new(),
            total_count: 999,
            next_cursor: None,
            append: false,
            group_count: 0,
        },
    );
    assert_eq!(context.state.total_results, 0);
    assert!(context.state.is_searching);
    update::update(
        &mut context,
        SearchMessage::SearchError {
            identity: old,
            error: "old network failure".into(),
        },
    );
    assert!(context.state.error.is_none());
    assert!(context.state.is_searching);
    for change in ["server/account-B", "other-server/account-A"] {
        let request = identity(&context);
        context.scope = change.into();
        assert!(!update::is_current(&context, &request));
    }
    let request = identity(&context);
    context.state.search_fields = vec![SearchField::Cast];
    assert!(!update::is_current(&context, &request));
    let request = identity(&context);
    context.state.library_id = Some(ferrex_model::LibraryId(Uuid::new_v4()));
    assert!(!update::is_current(&context, &request));
}
#[tokio::test]
async fn cold_cache_keeps_server_cards_and_load_more_fetches_cursor() {
    let api = TestApiService::default();
    api.set_global_search_response(api_page(Some("page-2".into())));
    let service =
        Arc::new(SearchService::new(Some(Arc::new(api.clone())), None));
    let first = service
        .search_page("Signal", &[SearchField::Title], None, 1, None)
        .await
        .unwrap();
    assert_eq!(first.results.len(), 1);
    assert_eq!(first.results[0].title, "Signal");
    assert_eq!(first.results[0].match_label, "Exact · Title match");
    let mut context = Context {
        state: SearchState::default(),
        service,
        scope: "server/account-A".into(),
    };
    context.state.query = "Signal".into();
    context.state.total_results = first.total_groups;
    context.state.loaded_groups = 1;
    context.state.next_cursor = first.next_cursor;
    context.state.results = first.results;
    api.set_global_search_response(api_page(None));
    let DomainTask::Future(task) =
        update::update(&mut context, SearchMessage::LoadMore).task
    else {
        panic!("Load More must fetch a page");
    };
    let received = task.await;
    update::update(&mut context, received);
    assert_eq!(
        api.global_search_requests()
            .last()
            .unwrap()
            .cursor
            .as_deref(),
        Some("page-2")
    );
    assert_eq!(context.state.results.len(), 2);
    assert!(context.state.next_cursor.is_none());
    api.fail_next_global_search("offline");
    assert!(
        context
            .service
            .search_page("Signal", &[SearchField::Title], None, 1, None)
            .await
            .is_err(),
        "network failure must never become empty success"
    );
}

#[tokio::test]
async fn discover_requires_explicit_action_and_stale_start_is_cancelled() {
    use ferrex_core::api::types::{lab::ProposalStatus, semantic_discovery::*};
    let api = Arc::new(TestApiService::default());
    api.set_global_search_response(api_page(None));
    let id = Uuid::new_v4();
    let run_id = Uuid::new_v4();
    api.set_discovery_response(
        DiscoveryStartResponse {
            proposal_id: id,
            run_id,
        },
        DiscoveryRunRecord {
            failure: None,
            proposal_id: id,
            run_id,
            status: ProposalStatus::Queued,
            proposal: None,
            error: None,
        },
    );
    let mut context = Context {
        state: SearchState::default(),
        service: Arc::new(SearchService::new(Some(api.clone()), None)),
        scope: "server/account-A".into(),
    };
    context.state.query = "Dramas like Signal".into();
    let DomainTask::Future(task) =
        update::update(&mut context, SearchMessage::ExecuteSearch).task
    else {
        panic!("Search must fetch")
    };
    update::update(&mut context, task.await);
    assert!(
        api.discovery_requests().is_empty(),
        "Search/Enter cannot dispatch semantic work"
    );
    let DomainTask::Future(task) =
        update::update(&mut context, SearchMessage::Discover).task
    else {
        panic!("Discover must dispatch explicitly")
    };
    let started = task.await;
    assert_eq!(api.discovery_requests().len(), 1);
    assert!(!api.discovery_requests()[0].use_watch_history);
    update::update(
        &mut context,
        SearchMessage::UpdateQuery("Other query".into()),
    );
    let DomainTask::Future(cancel) = update::update(&mut context, started).task
    else {
        panic!("Late preparation must cancel its run")
    };
    cancel.await;
    assert_eq!(api.discovery_cancellations(), vec![id]);
    assert!(!context.state.is_discovering);
    assert!(context.state.discovery.is_none());
}

#[tokio::test]
async fn discovery_preserves_supported_filters_and_rejects_unsupported_filters_before_dispatch()
 {
    use ferrex_core::{
        api::types::ScalarRange,
        query::types::{MediaFilters, MediaTypeFilter},
    };
    let api = Arc::new(TestApiService::default());
    let id = Uuid::new_v4();
    let run_id = Uuid::new_v4();
    api.set_discovery_response(
        ferrex_core::api::types::semantic_discovery::DiscoveryStartResponse {
            proposal_id: id,
            run_id,
        },
        ferrex_core::api::types::semantic_discovery::DiscoveryRunRecord {
            failure: None,
            proposal_id: id,
            run_id,
            status: ferrex_core::api::types::lab::ProposalStatus::Queued,
            proposal: None,
            error: None,
        },
    );
    let library = ferrex_model::LibraryId(Uuid::new_v4());
    let service = SearchService::new(Some(api.clone()), None);
    let filters = MediaFilters {
        media_type: Some(MediaTypeFilter::Movie),
        genres: vec!["Mystery".into()],
        year_range: Some(ScalarRange {
            min: 1990,
            max: 2024,
        }),
        library_ids: vec![library.0],
        ..Default::default()
    };
    service
        .start_discovery("quiet mysteries", Some(library), filters.clone(), 35)
        .await
        .unwrap();
    let request = api.discovery_requests().pop().unwrap();
    assert_eq!(request.target_count, 35);
    assert_eq!(request.library_ids, vec![library]);
    assert_eq!(
        request.filters.media_kinds,
        vec![ferrex_core::api::types::lab::MediaKind::Movie]
    );
    assert_eq!(request.filters.genres_any, vec!["Mystery"]);
    assert_eq!(request.filters.min_year, Some(1990));
    assert_eq!(request.filters.max_year, Some(2024));
    let mut unsupported = filters;
    unsupported.resolution_range = Some(ScalarRange {
        min: 2160,
        max: 4320,
    });
    assert!(
        service
            .start_discovery("quiet mysteries", Some(library), unsupported, 35)
            .await
            .unwrap_err()
            .to_string()
            .contains("resolution")
    );
    assert_eq!(
        api.discovery_requests().len(),
        1,
        "unsupported hard constraints must fail before dispatch"
    );
    let mut context = Context {
        state: SearchState::default(),
        service: Arc::new(service),
        scope: "server/account-A".into(),
    };
    context.state.query = "A".into();
    let old = identity(&context);
    context.state.filters.genres = vec!["Drama".into()];
    assert!(
        !update::is_current(&context, &old),
        "filter changes must invalidate success and errors"
    );
}

#[tokio::test]
async fn explicit_fuzzy_flag_reaches_the_server() {
    let api = Arc::new(TestApiService::default());
    api.set_global_search_response(api_page(None));
    let service = SearchService::new(Some(api.clone()), None);
    service
        .search(
            "Arival",
            &[SearchField::Title],
            ferrex_player_search::types::SearchStrategy::Server,
            None,
            false,
        )
        .await
        .unwrap();
    assert!(!api.global_search_requests()[0].fuzzy);
}
