//! Native result reachability, resize and caller-restoration gate.
use super::collection_save_tests::{Step, stage};
use super::*;
use ferrex_core::{
    api::types::semantic_discovery::*, query::types::SearchField,
};
use ferrex_model::{MediaID, MovieID};
use ferrex_player_ui::domains::search::{
    SearchMessage, SearchPresentation, SearchResponse, types::SearchMediaTab,
};
use ferrex_player_ui::domains::ui::{messages::UiMessage, types::ViewState};
use ferrex_player_ui::infra::api_types::Media;

fn fixture() -> State {
    search_fixture(SearchPresentation::Overlay)
}

fn search_fixture(presentation: SearchPresentation) -> State {
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state = PlayerScenario::DesktopAtmosphereLibrary.build(&config);
    let media = state
        .domains
        .library
        .state
        .repo_accessor
        .get_all_media()
        .unwrap();
    let rows: Vec<_> = media
        .into_iter()
        .filter(|m| matches!(m, Media::Movie(_)))
        .map(|media| {
            let Media::Movie(movie) = &media else {
                unreachable!()
            };
            SearchResponse {
                title: movie.title.to_string(),
                group_id: movie.id.to_string(),
                media_ref: Some(media.clone()),
                subtitle: Some("Movie".into()),
                year: movie
                    .details
                    .release_date
                    .as_deref()
                    .and_then(|date| date.get(..4))
                    .and_then(|year| year.parse().ok()),
                poster_url: None,
                match_label: "Title match".into(),
                search_match: None,
                is_episode_match: false,
                discovery_facts: vec![],
                discovery_interpretation: None,
                discovery_selection_rationale: None,
                match_field: SearchField::Title,
                library_id: None,
            }
        })
        .collect();
    assert!(rows.len() >= 6);
    let query = "An evening of science fiction".to_owned();
    if presentation == SearchPresentation::Page {
        // A desktop results page owns a navigation frame. Use the real
        // entry path so Back has a caller and a session to restore.
        drop(ferrex_player_ui::domains::ui::search_surface::open_overlay(
            &mut state,
            Some(query.clone()),
        ));
        drop(
            ferrex_player_ui::domains::ui::search_sessions::result_route(
                &mut state, true,
            ),
        );
    }
    let search = &mut state.domains.search.state;
    search.query = query;
    search.total_results = rows.len();
    search.loaded_groups = rows.len();
    search.results = rows;
    search.presentation = presentation;
    state
}

fn assert_last_visible(state: &State, size: Size) {
    let mut simulator = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        ferrex_player_ui::domains::ui::views::components::view_search_overlay(
            state,
        )
        .unwrap(),
    );
    let last = state.domains.search.state.results.len() - 1;
    let target = simulator
        .find(iced_test::selector::id(format!("search-result:{last}")))
        .unwrap();
    assert!(
        target.visible_bounds().is_some_and(|b| b.height > 20.0),
        "last result must be reachable at {size:?}"
    );
    let panel = simulator
        .find(iced_test::selector::id("search-desktop-panel"))
        .unwrap();
    assert!(
        panel.bounds().width > size.width - 2.0,
        "search must use the window width"
    );
}

/// A bounded visual recipe for the new material. Existing window and caller
/// checks are separate; this capture never drives the user's desktop.
#[test]
#[ignore = "requires the native renderer and retained curated artwork"]
fn native_search_result_material() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let state = fixture();
    let request = match state.domains.search.state.results[0]
        .media_ref
        .as_ref()
        .unwrap()
    {
        Media::Movie(movie) => ferrex_model::ImageRequest::new(
            movie.details.primary_backdrop_iid.unwrap(),
            ferrex_model::ImageSize::Backdrop(
                ferrex_model::BackdropSize::W1280,
            ),
        ),
        _ => unreachable!(),
    };
    assert!(state.image_service.get(&request).is_some());
    let mut state = stage(
        state,
        &[Step::Frames(12)],
        &evidence.join("search-material.png"),
        Size::new(2560.0, 1440.0),
    );
    state.domains.search.state.window_scroll_offset = 0.0;
    stage(
        state,
        &[Step::Frames(4)],
        &evidence.join("search-material-short.png"),
        Size::new(1280.0, 700.0),
    );
}

#[test]
#[ignore = "native match sections, query emphasis and retained result focus"]
fn native_search_match_sections() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let evidence =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&evidence).unwrap();
    let mut state = fixture();
    let search = &mut state.domains.search.state;
    search.query = "arrí".into();
    search.results.sort_by_key(|row| row.title != "Arrival");
    assert_eq!(search.results[0].title, "Arrival");
    // Controlled evidence exercises the boundary and does not assert film credits.
    for (index, row) in search.results.iter_mut().enumerate() {
        use ferrex_player_ui::domains::search::presentation::{
            SearchMatchPresentation, SearchResultSection,
        };
        row.search_match = Some(SearchMatchPresentation {
            section: if index == 0 {
                SearchResultSection::Titles
            } else {
                SearchResultSection::People
            },
            highlight_title: index == 0,
        });
        if index > 0 {
            row.match_field = SearchField::Cast;
            row.match_label = "Prefix · Cast: Fixture credit".into();
        }
    }
    for (name, size, scale) in [
        ("standard", Size::new(1620., 1080.), 1.),
        ("narrow", Size::new(640., 900.), 1.),
        ("large-text", Size::new(1280., 1440.), 1.5),
    ] {
        state.domains.search.state.reset_result_positions();
        state.domains.ui.state.scaling_context.set_user_scale(scale);
        ferrex_player_ui::domains::settings::update::refresh_scaled_runtime(
            &mut state,
        );
        state = stage(
            state,
            &[Step::Frames(4)],
            &evidence.join(format!("search-matches-{name}.png")),
            size,
        );
        assert_eq!(state.domains.search.state.results[0].title, "Arrival");
        for expected in [0, 1] {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                size,
                ferrex_player_ui::domains::ui::views::components::view_search_overlay(
                    &state,
                )
                .unwrap(),
            );
            ui.tap_key(iced::keyboard::key::Named::ArrowDown);
            for message in ui.into_messages() {
                if let DomainMessage::Search(message) = message {
                    drop(ferrex_player_ui::domains::search::update::update(
                        &mut state, message,
                    ));
                }
            }
            assert_eq!(
                state.domains.search.state.selected_index,
                Some(expected),
                "headings must not take result focus"
            );
        }
    }
    let search = &mut state.domains.search.state;
    search.query = "premier contact".into();
    search.results.truncate(1);
    search.results[0].match_label =
        "Exact · Alternate title: Premier Contact".into();
    search.reset_result_positions();
    state.domains.ui.state.scaling_context.set_user_scale(1.);
    ferrex_player_ui::domains::settings::update::refresh_scaled_runtime(
        &mut state,
    );
    stage(
        state,
        &[Step::Frames(4)],
        &evidence.join("search-alternate-title.png"),
        Size::new(640., 900.),
    );
}

/// Material-only layouts on an isolated native renderer. No live-window,
/// navigation, inference or previously accepted caller-restoration checks.
#[test]
#[ignore = "requires the native renderer and retained curated artwork"]
fn native_search_material_variants() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let evidence =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&evidence).unwrap();
    let mut state = fixture();
    // Deterministic visual comparisons, including a saturated, dark and bright
    // image. The real results order is untouched outside this fixture.
    state
        .domains
        .search
        .state
        .results
        .sort_by(|a, b| a.title.cmp(&b.title));
    state.domains.search.state.selected_index = Some(0);
    for (name, size, scale) in [
        ("horizontal", Size::new(1280., 700.), 1.),
        ("narrow", Size::new(640., 900.), 1.),
        ("large-text", Size::new(1280., 1440.), 1.5),
        ("4k", Size::new(3840., 2160.), 1.),
    ] {
        state.domains.ui.state.scaling_context.set_user_scale(scale);
        ferrex_player_ui::domains::settings::update::refresh_scaled_runtime(
            &mut state,
        );
        state = stage(
            state,
            &[Step::Frames(4)],
            &evidence.join(format!("material-{name}.png")),
            size,
        );
    }
    // The shared cache is the only artwork source: revocation must remove the
    // sharp background and reflection together, with no private derivative.
    state.image_service.revoke_content_access();
    state.domains.search.state.results.truncate(1);
    stage(
        state,
        &[Step::Frames(4)],
        &evidence.join("material-revoked-fallback.png"),
        Size::new(640., 900.),
    );
}

#[test]
#[ignore = "requires the native renderer and retained curated artwork"]
fn native_search_material_poster() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let evidence =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    let mut state = fixture();
    state
        .domains
        .search
        .state
        .results
        .sort_by(|a, b| a.title.cmp(&b.title));
    state.domains.search.state.selected_index = Some(0);
    // Native narrow capture: the first poster spans x35..111, y397..511.
    // Actual pointer input must pass through the new material/focus layers.
    let state = stage(
        state,
        &[
            Step::Input("move (60,430)"),
            Step::Input("click right"),
            Step::Frames(64),
        ],
        &evidence.join("material-poster-menu.png"),
        Size::new(640., 900.),
    );
    let key = state
        .domains
        .ui
        .state
        .poster_menu_open
        .as_ref()
        .expect("right-click must reach the production poster");
    assert!(state.domains.ui.state.poster_menu_states[key].angle.cos() < -0.95);
    assert_eq!(
        key.item_identity.as_deref(),
        Some(
            format!(
                "search:{}:poster",
                state.domains.search.state.results[0].group_id
            )
            .as_str()
        ),
        "the visible Search poster must own the interaction"
    );
    assert_eq!(state.domains.search.state.selected_index, Some(0));
}

/// A mixed, authorized production-view fixture. Episode identities/metadata and
/// stills are authored test data, not claimed to be real catalogue matches.
fn grouped_fixture() -> State {
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let seeded = PlayerScenario::DesktopSeriesDetail.build(&config);
    let repo = &seeded.domains.library.state.repo_accessor;
    let ViewState::SeriesDetail { series_id, .. } =
        seeded.domains.ui.state.view
    else {
        panic!("expected seeded series");
    };
    let season = repo.get_series_seasons(&series_id).unwrap().remove(0);
    let templates = repo.get_season_episodes(&season.id).unwrap();
    assert!(!templates.is_empty());
    // Install this state's production image context last, after the donor fixture.
    let mut state = fixture();
    state
        .domains
        .search
        .state
        .results
        .sort_by(|a, b| a.title.cmp(&b.title));
    let Media::Series(series) = repo.get(&MediaID::Series(series_id)).unwrap()
    else {
        panic!("expected seeded series");
    };
    for (iid, size) in [
        (
            series.details.primary_poster_iid,
            ferrex_model::ImageSize::poster(),
        ),
        (
            series.details.primary_backdrop_iid,
            ferrex_model::ImageSize::Backdrop(
                ferrex_model::BackdropSize::W1280,
            ),
        ),
    ] {
        if let Some(iid) = iid {
            let request = ferrex_model::ImageRequest::new(iid, size);
            if let Some(handle) = seeded.image_service.get(&request) {
                state.image_service.mark_loaded(&request, handle, 0);
            }
        }
    }
    let group = series.id.to_string();
    let mut rows = vec![state.domains.search.state.results[0].clone()];
    rows.push(SearchResponse {
        title: series.title.to_string(),
        group_id: group.clone(),
        year: Some(2023),
        subtitle: Some("8 matching episodes".into()),
        media_ref: Some(Media::Series(series.clone())),
        poster_url: None,
        match_label: String::new(),
        search_match: None,
        is_episode_match: false,
        discovery_facts: vec![],
        discovery_interpretation: None,
        discovery_selection_rationale: None,
        match_field: SearchField::Title,
        library_id: Some(series.library_id),
    });
    for i in 0..8 {
        let mut episode = templates[i % templates.len()].clone();
        episode.id = ferrex_model::EpisodeID(uuid::Uuid::from_u128(
            0xabc000 + i as u128,
        ));
        episode.series_id = series.id;
        episode.library_id = series.library_id;
        episode.details.episode_number = i as u16 + 1;
        episode.episode_number =
            ferrex_model::numbers::EpisodeNumber::from(i as u16 + 1);
        episode.details.name = if i == 7 {
            "The Broadcast Cipher — A Very Long Finale Title to Inspect".into()
        } else {
            format!("The Broadcast Cipher, Part {}", i + 1)
        };
        if let Some(iid) = episode.details.primary_still_iid {
            let request = ferrex_model::ImageRequest::new(
                iid,
                ferrex_model::ImageSize::thumbnail(),
            );
            if let Some(handle) = seeded.image_service.get(&request) {
                state.image_service.mark_loaded(
                    &request,
                    handle,
                    256 * 144 * 4,
                );
            }
        }
        // Also cover missing artwork without changing the row's geometry.
        if i == 1 {
            episode.details.primary_still_iid = None;
        }
        rows.push(SearchResponse {
            title: episode.details.name.clone(),
            group_id: group.clone(),
            year: Some(2023),
            subtitle: None,
            media_ref: Some(Media::Episode(Box::new(episode))),
            poster_url: None,
            match_label: String::new(),
            search_match: None,
            is_episode_match: true,
            discovery_facts: vec![],
            discovery_interpretation: None,
            discovery_selection_rationale: None,
            match_field: SearchField::Title,
            library_id: Some(series.library_id),
        });
    }
    rows.extend(state.domains.search.state.results.iter().skip(1).cloned());
    let groups = rows.iter().filter(|row| !row.is_episode_match).count();
    state.domains.search.state.results = rows;
    state.domains.search.state.loaded_groups = groups;
    state.domains.search.state.total_results = groups;
    state.domains.search.state.query = "cipher".into();
    state.domains.search.state.query = "cipher".into();
    state
}

fn discovery_fixture() -> State {
    let mut state = fixture();
    state.domains.ui.state.search_sessions.workspace =
        ferrex_player_ui::domains::ui::search_sessions::Workspace::Builder;
    state
        .domains
        .search
        .state
        .results
        .sort_by(|a, b| a.title.cmp(&b.title));
    state.domains.search.state.results.truncate(2);
    let choices = state.domains.search.state.results.iter().map(|row| {
        let Media::Movie(movie) = row.media_ref.as_ref().unwrap() else { unreachable!() };
        DiscoveryChoice {
                selection_rationale: None,
            uncertain: None,
            media_id: MediaID::Movie(movie.id), title: row.title.clone(),
            evidence_reference: row.group_id.clone(),
            facts: vec![format!("Year: {}", row.year.unwrap()), "Genre: Science Fiction".into()],
            interpretation: format!("Catalog evidence used.\nYear: {}; genres: Science Fiction.", row.year.unwrap()),
            card: Some(ferrex_core::api::types::search::GlobalSearchCard {
                id: row.group_id.clone(), media_id: MediaID::Movie(movie.id), library_id: movie.library_id,
                title: row.title.clone(), subtitle: Some("Movie".into()), year: row.year.map(|year| year as u16),
                poster_iid: movie.details.primary_poster_iid, poster_path: None, media: row.media_ref.clone().unwrap(),
            }),
        }
    }).collect();
    let proposal = DiscoveryProposal {
        query_plan: None,
        evaluation: None,
        eligibility: None,
        selection_contract_version: Some(2),
        id: uuid::Uuid::new_v4(),
        run_id: uuid::Uuid::new_v4(),
        owner_id: uuid::Uuid::new_v4(),
        server_id: uuid::Uuid::new_v4(),
        policy_revision: 1,
        corpus_revision: 1,
        request: DiscoveryRequest {
            pipeline: Default::default(),
            request_id: uuid::Uuid::new_v4(),
            prompt: "An evening of science fiction".into(),
            library_ids: vec![],
            filters: Default::default(),
            reference_media_ids: vec![],
            pinned_media_ids: vec![],
            target_count: 3,
            use_watch_history: false,
            language: None,
        },
        candidates: vec![],
        reference_context: vec![],
        coverage: DiscoveryCoverage {
            candidate_works: 3,
            ..Default::default()
        },
        choices,
        notices: vec![
            "One selection was omitted after identity validation.".into(),
        ],
        model: NEMOTRON_MODEL.into(),
    };
    state.domains.search.state.results =
        ferrex_player_ui::domains::search::SearchService::discovery_results(
            &proposal,
        );
    state.domains.search.state.discovery = Some(proposal);
    state.domains.search.state.total_results = 2;
    state.domains.search.state.loaded_groups = 2;
    state
}

/// Inspect the additive eligibility contract without replaying discovery or
/// the already accepted Search window/navigation suite.
#[test]
#[ignore = "native effective requirements and empty Discover presentation"]
fn native_discovery_eligibility() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let evidence =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&evidence).unwrap();
    let mut state = discovery_fixture();
    state.domains.search.state.query =
        "science fiction from 1979 through 2024".into();
    let proposal = state.domains.search.state.discovery.as_mut().unwrap();
    proposal.request.prompt = state.domains.search.state.query.clone();
    proposal.eligibility = Some(DiscoveryEligibility {
        version: 1,
        filters: ferrex_core::api::types::lab::HardFilters {
            min_year: Some(1979),
            max_year: Some(2024),
            genres_all: vec!["Science Fiction".into()],
            ..Default::default()
        },
        recognized_clauses: vec![
            "1979 through 2024".into(),
            "science fiction".into(),
        ],
    });
    proposal.coverage.scanned_works = 3210;
    proposal.coverage.eligible_works = 438;
    proposal.coverage.candidate_works = 147;
    proposal.coverage.complete = true;
    proposal.notices.clear();
    let plan = ferrex_core::api::types::semantic_discovery::DiscoveryQueryPlan {
        version: 1, logic: None, explicit_filters: proposal.request.filters.clone(), hard_filters: proposal.request.filters.clone(),
        semantic_criteria: vec![ferrex_core::api::types::semantic_discovery::DiscoverySemanticCriterion {
                    research_recipe: None,
            id: "evening_fit".into(), question: "Does this work suit the requested science fiction evening?".into(),
            scope: "the individual work".into(), positive_criteria: vec!["Suitable science fiction mood".into()], ..Default::default()
        }], assumptions: vec![], recognized_clauses: vec![], conflicts: vec![],
    };
    proposal.evaluation = Some(ferrex_core::api::types::semantic_discovery::DiscoveryEvaluationSnapshot {
        version: 1, revision: "isolated-native-evaluation-v1".into(),
        query_plan_revision: ferrex_core::application::lab_selection::canonical_hash(&plan).unwrap(),
        evaluated_count: proposal.choices.len(), classified_count: proposal.choices.len(), inspected_count: proposal.choices.len(), complete: true, partial_reason: None,
    });
    proposal.query_plan = Some(plan);
    let original = serde_json::to_vec(&proposal).unwrap();
    let generation = state.domains.search.state.generation;
    let size = Size::new(1620., 1080.);
    {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            size,
            ferrex_player_ui::domains::ui::views::components::view_search_overlay(&state)
                .unwrap(),
        );
        assert!(
            ui.find(iced_test::selector::id("search-effective-requirements"))
                .unwrap()
                .visible_bounds()
                .is_some()
        );
    }
    state = stage(
        state,
        &[Step::Frames(4)],
        &evidence.join("eligibility.png"),
        size,
    );
    assert_eq!(
        serde_json::to_vec(
            state.domains.search.state.discovery.as_ref().unwrap()
        )
        .unwrap(),
        original
    );
    assert_eq!(state.domains.search.state.generation, generation);
    // Unknown eligibility is retained but is never interpreted as constraints.
    state
        .domains
        .search
        .state
        .discovery
        .as_mut()
        .unwrap()
        .eligibility
        .as_mut()
        .unwrap()
        .version = 99;
    {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            size,
            ferrex_player_ui::domains::ui::views::components::view_search_overlay(&state)
                .unwrap(),
        );
        assert!(
            ui.find(iced_test::selector::id("search-effective-requirements"))
                .is_err()
        );
    }
    let proposal = state.domains.search.state.discovery.as_mut().unwrap();
    proposal.eligibility = None;
    proposal.choices.clear();
    proposal.request.prompt = "classic sci-fi from before CGI".into();
    proposal.notices = vec!["Two selections were omitted because their cited evidence could not be used.".into()];
    state.domains.search.state.query = proposal.request.prompt.clone();
    state.domains.search.state.query = proposal.request.prompt.clone();
    state.domains.search.state.results.clear();
    state.domains.search.state.loaded_groups = 0;
    state.domains.search.state.total_results = 0;
    state = stage(
        state,
        &[Step::Frames(4)],
        &evidence.join("empty-discover.png"),
        size,
    );
    assert_eq!(state.domains.search.state.generation, generation);
}

fn builder_capabilities() -> DiscoveryPipelineCapabilities {
    DiscoveryPipelineCapabilities {
        plan_edit_v1: false,
        version: 1,
        enabled: true,
        profiles: vec![
            DiscoveryPipelineProfile::Super,
            DiscoveryPipelineProfile::Hosted,
        ],
        classifier_available: true,
        max_evaluated_candidates: 4096,
        max_requested_count: 10000,
    }
}

pub(super) fn reviewed_fixture() -> State {
    use ferrex_player_ui::common::messages::ContentTaskAuthority;
    let mut state = discovery_fixture();
    let snapshot = ContentTaskAuthority::capture(&state)
        .unwrap()
        .snapshot
        .unwrap();
    let grant = DiscoveryAuthority {
        owner_id: snapshot.account_id,
        server_id: snapshot.server_id,
        policy_revision: snapshot.policy_revision,
        corpus_revision: snapshot.corpus_revision,
    };
    let proposal = state.domains.search.state.discovery.as_mut().unwrap();
    proposal.owner_id = grant.owner_id;
    proposal.server_id = grant.server_id;
    proposal.policy_revision = grant.policy_revision;
    proposal.corpus_revision = grant.corpus_revision;
    proposal.notices.clear();
    let request_id = proposal.request.request_id;
    let rule = DiscoveryRule {
        original_filters: None,
        pipeline: Default::default(),
        version: 1,
        prompt: proposal.request.prompt.clone(),
        library_ids: vec![],
        filters: Default::default(),
        reference_media_ids: vec![],
        target_count: 3,
        use_watch_history: false,
        language: None,
        steering: vec![],
    };
    let op = DiscoveryOperation {
        plan_edit: None,
        progress: None,
        request_id,
        authority: grant.clone(),
        record: DiscoveryRunRecord {
            proposal_id: proposal.id,
            run_id: proposal.run_id,
            status: ferrex_core::api::types::lab::ProposalStatus::Succeeded,
            proposal: Some(proposal.clone()),
            error: None,
            failure: None,
        },
        proposal_revision: Some("isolated-native-fixture-v1".into()),
        rule,
        refinement: None,
        comparison: None,
    };
    state.domains.ui.state.exploration.current = Some(op);
    state.domains.ui.state.exploration.pipeline_capabilities =
        Some(builder_capabilities());
    // IDs and drafts only; never seeded cached artwork or credentials. All
    // displayed cards/art are the existing authorized production fixture.
    state.domains.ui.state.exploration.journal = Some(serde_json::from_value(serde_json::json!({
        "version": 2, "server_url": state.server_url, "authority": grant,
        "pipeline": ferrex_core::api::types::semantic_discovery::DiscoveryPipelineOptions::default(),
        "current_request": request_id, "preview_request": null, "created_request": null,
        "keeps": [], "excluded": [], "draft": null, "save": null, "pending": null,
        "selected": null, "scroll_y": 0.0
    })).unwrap());
    state
}

/// A confirmed, hydrated terminal failure with no published proposal. This
/// serialized journal holds only the original command and decision bindings.
fn terminal_failure_fixture() -> State {
    let mut state = reviewed_fixture();
    let mut operation =
        state.domains.ui.state.exploration.current.take().unwrap();
    let mut request = operation.record.proposal.take().unwrap().request;
    request.prompt = "Adam Sandler in substantial dramatic roles".into();
    operation.rule = DiscoveryRule::from_request(&request);
    operation.record.status =
        ferrex_core::api::types::lab::ProposalStatus::Failed;
    operation.record.failure = Some(
        DiscoveryFailure::new(
            DiscoveryFailureKind::ProviderOutput,
            DiscoveryFailureStage::Planning,
            true,
            DiscoveryFailureDetails {
                validation_repairs: Some(2),
                model_dispatches: Some(8),
                missing_clause_mappings: Some(1),
                unused_predicates: Some(2),
                unknown_predicates: Some(0),
                ..Default::default()
            },
        )
        .with_reason(DiscoveryFailureReason::ClauseMappings),
    );
    operation.record.error = None;
    operation.proposal_revision = None;
    let decision_revision =
        ferrex_core::application::lab_selection::canonical_hash(
            &serde_json::json!({
                "current_request": null, "current_revision": null,
                "keeps": [], "excluded": [], "additions": [],
                "draft": null, "save": null
            }),
        )
        .unwrap();
    let mut journal = serde_json::to_value(
        state.domains.ui.state.exploration.journal.as_ref().unwrap(),
    )
    .unwrap();
    journal["current_request"] = serde_json::Value::Null;
    journal["failed_attempt"] = serde_json::json!({
        "command": {"kind": "discover", "request": request},
        "proposal_id": operation.record.proposal_id,
        "run_id": operation.record.run_id,
        "decision_revision": decision_revision,
    });
    state.domains.ui.state.exploration.journal =
        Some(serde_json::from_value(journal).unwrap());
    state.domains.ui.state.exploration.failed_operation = Some(operation);
    state.domains.ui.state.exploration.failure_details_open = true;
    // Keep the failed Super request intact while the server now offers only
    // Luna. The production view must offer an explicit fresh retry.
    state.domains.ui.state.exploration.pipeline_capabilities =
        Some(DiscoveryPipelineCapabilities {
            plan_edit_v1: false,
            version: 1,
            enabled: true,
            profiles: vec![DiscoveryPipelineProfile::Hosted],
            classifier_available: true,
            max_evaluated_candidates: 100_000,
            max_requested_count: 10_000,
        });
    let search = &mut state.domains.search.state;
    search.query = request.prompt.clone();
    search.discovery = None;
    search.results.clear();
    search.total_results = 0;
    search.loaded_groups = 0;
    search.is_searching = false;
    search.is_discovering = false;
    state.domains.search.state.query = request.prompt;
    state
}

/// The actual production failure view and action messages at the user's short
/// window and a larger desktop. No action is dispatched to a controller/API.
#[test]
#[ignore = "native terminal discovery failure recovery composition"]
fn native_discovery_terminal_failure_recovery() {
    use ferrex_player_ui::domains::ui::exploration::{
        self, Message as Explore,
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let evidence =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&evidence).unwrap();
    let mut state = terminal_failure_fixture();
    for (name, size) in [
        ("planning-failure-small", Size::new(646., 369.)),
        ("terminal-failure-short", Size::new(924., 538.)),
        ("terminal-failure-desktop", Size::new(1620., 1080.)),
    ] {
        for (id, expected) in [
            (
                "exploration-retry-failed-primary",
                Explore::RetryFailedWithPrimary,
            ),
            ("exploration-edit-failed", Explore::EditFailed),
            ("exploration-failure-details", Explore::FailureDetails),
        ] {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                size,
                ferrex_player_ui::domains::ui::views::components::view_search_overlay(
                    &state,
                )
                .unwrap(),
            );
            assert!(
                ui.find(iced_test::selector::id("search-empty-results"))
                    .is_err(),
                "a stopped discovery cannot report that no catalogue matches exist"
            );
            let reason = ui
                .find(iced_test::selector::id("exploration-failure-reason"))
                .unwrap();
            assert!(
                reason
                    .visible_bounds()
                    .is_some_and(|bounds| bounds.height > 10.),
                "the human failure reason must remain visible at {size:?}"
            );
            let mut control = ui.find(iced_test::selector::id(id)).unwrap();
            if !control
                .visible_bounds()
                .is_some_and(|bounds| bounds.height > 20.)
            {
                ui.point_at(iced::Point::new(
                    size.width - 26.,
                    size.height * 0.7,
                ));
                ui.simulate([iced::Event::Mouse(
                    iced::mouse::Event::WheelScrolled {
                        delta: iced::mouse::ScrollDelta::Pixels {
                            x: 0.,
                            y: -180.,
                        },
                    },
                )]);
                control = ui.find(iced_test::selector::id(id)).unwrap();
            }
            assert!(
                control
                    .visible_bounds()
                    .is_some_and(|bounds| bounds.height > 20.),
                "{id} must remain visible at {size:?}"
            );
            ui.click(iced_test::selector::id(id)).unwrap();
            let messages = ui.into_messages().collect::<Vec<_>>();
            assert_eq!(messages.iter().filter(|message| matches!(message,
                DomainMessage::Ui(UiMessage::Exploration(message))
                if std::mem::discriminant(message) == std::mem::discriminant(&expected))).count(), 1);
            assert!(!messages.iter().any(|message| matches!(
                message,
                DomainMessage::Ui(UiMessage::Exploration(
                    Explore::Start | Explore::SubmitEditedFailed
                ))
            )));
        }
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            size,
            ferrex_player_ui::domains::ui::views::components::view_search_overlay(&state)
                .unwrap(),
        );
        ui.point_at(iced::Point::new(size.width - 26., size.height * 0.7));
        ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
            delta: iced::mouse::ScrollDelta::Pixels { x: 0., y: -1000. },
        })]);
        assert!(
            ui.find(iced_test::selector::id("exploration-failure-diagnostic"))
                .unwrap()
                .visible_bounds()
                .is_some_and(|bounds| bounds.height >= 20.),
            "planning details must be readable after scrolling at {size:?}"
        );
        drop(ui);
        state = stage(
            state,
            &[Step::Frames(4)],
            &evidence.join(format!("{name}.png")),
            size,
        );
        assert!(state.domains.ui.state.exploration.pending().is_none());
    }
    // Provider filtering remains a distinct nonretryable recovery policy.
    let mut filtered = terminal_failure_fixture();
    filtered
        .domains
        .ui
        .state
        .exploration
        .failed_operation
        .as_mut()
        .unwrap()
        .record
        .failure = Some(DiscoveryFailure::new(
        DiscoveryFailureKind::ContentFilter,
        DiscoveryFailureStage::Planning,
        false,
        DiscoveryFailureDetails::default(),
    ));
    filtered.domains.ui.state.exploration.failure_details_open = false;
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(646., 369.),
        ferrex_player_ui::domains::ui::views::components::view_search_overlay(
            &filtered,
        )
        .unwrap(),
    );
    assert!(
        ui.find(iced_test::selector::id("exploration-retry-failed"))
            .is_err()
    );
    assert!(
        ui.find(iced_test::selector::id("exploration-retry-failed-primary"))
            .is_err()
    );
    ui.click(iced_test::selector::id("exploration-edit-failed"))
        .unwrap();
    assert_eq!(
        ui.into_messages()
            .filter(|message| matches!(
                message,
                DomainMessage::Ui(UiMessage::Exploration(Explore::EditFailed))
            ))
            .count(),
        1
    );
    stage(
        filtered,
        &[Step::Frames(4)],
        &evidence.join("filtered-failure-small.png"),
        Size::new(646., 369.),
    );
    // Ordinary completed empty search retains its established message.
    let mut empty = fixture();
    empty.domains.search.state.results.clear();
    empty.domains.search.state.loaded_groups = 0;
    empty.domains.search.state.total_results = 0;
    let mut empty_ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(924., 538.),
        ferrex_player_ui::domains::ui::views::components::view_search_overlay(
            &empty,
        )
        .unwrap(),
    );
    assert!(
        empty_ui
            .find(iced_test::selector::id("search-empty-results"))
            .is_ok()
    );
    // A narrow production-status reading surface must wrap the same fixed
    // allowlisted reason, rather than clip it or invent longer provider text.
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(260., 600.),
        exploration::view::status(&state, 1.).unwrap(),
    );
    let reason = ui
        .find(iced_test::selector::id("exploration-failure-reason"))
        .unwrap();
    assert!(
        reason.bounds().height > 30. && reason.bounds().width <= 260.,
        "the complete human reason must wrap within the available width"
    );
}

#[test]
fn exploration_text_focus_keeps_query_editing_with_an_inspector_open() {
    use ferrex_player_ui::domains::ui::exploration::{
        self, Message as Explore,
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let mut state = reviewed_fixture();
    let _ = exploration::update(&mut state, Explore::Refine(None));
    state.domains.search.state.escape_pending = true;
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        Size::new(1620., 1080.),
        ferrex_player_ui::domains::ui::views::components::view_search_overlay(
            &state,
        )
        .unwrap(),
    );
    ui.click(iced_test::selector::id(
        ferrex_player_ui::domains::ui::windows::focus::SEARCH_WINDOW_INPUT_ID,
    ))
    .unwrap();
    ui.typewrite("jk");
    let messages = ui.into_messages().collect::<Vec<_>>();
    assert!(messages.iter().any(|m| matches!(
        m,
        DomainMessage::Search(SearchMessage::UpdateQuery(value)) if value.ends_with('k')
    )));
    assert!(!messages.iter().any(|m| matches!(
        m,
        DomainMessage::Search(
            SearchMessage::SelectNext | SearchMessage::SelectPrevious
        )
    )));
}

/// Local interaction/rendering of the production exploration controls. Server
/// submission, recovery and receipt behavior are exercised by controller tests.
#[test]
#[ignore = "native reviewed discovery inspector and Save composition"]
fn native_reviewed_discovery_controls() {
    use ferrex_player_ui::domains::ui::exploration::{
        self, Message as Explore,
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let evidence =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&evidence).unwrap();
    let mut state = reviewed_fixture();
    let first = state
        .domains
        .search
        .state
        .discovery
        .as_ref()
        .unwrap()
        .choices[0]
        .media_id;
    let size = Size::new(1620., 1080.);
    state = stage(
        state,
        &[Step::Frames(4)],
        &evidence.join("00-review.png"),
        size,
    );
    let messages = {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            size,
            ferrex_player_ui::domains::ui::views::components::view_search_overlay(&state)
                .unwrap(),
        );
        ui.click(iced_test::selector::id(format!("exploration-keep:{first}")))
            .unwrap();
        ui.into_messages().collect::<Vec<_>>()
    };
    assert_eq!(messages.len(), 1);
    let mut steps: Vec<_> = messages.into_iter().map(Step::Message).collect();
    steps.push(Step::Frames(4));
    state = stage(state, &steps, &evidence.join("01-kept.png"), size);
    assert!(state.domains.ui.state.exploration.is_kept(first));
    state = stage(
        state,
        &[
            Step::Input("click \"Refine\""),
            Step::Input("type \"A little more mysterious\""),
            Step::Frames(4),
        ],
        &evidence.join("02-refine.png"),
        size,
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .draft
            .as_ref()
            .unwrap()
            .instruction,
        "A little more mysterious"
    );
    // Explicit preview input must produce exactly its action, not another
    // Search request. Do not execute it against a live or parallel client.
    {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            size,
            ferrex_player_ui::domains::ui::views::components::view_search_overlay(&state)
                .unwrap(),
        );
        ui.click(iced_test::selector::id("exploration-preview"))
            .unwrap();
        assert_eq!(
            ui.into_messages()
                .filter(|m| matches!(
                    m,
                    DomainMessage::Ui(UiMessage::Exploration(
                        Explore::SubmitRefinement
                    ))
                ))
                .count(),
            1
        );
    }
    state = stage(
        state,
        &[
            Step::Input("type escape"),
            Step::Input("click \"Review\""),
            Step::Frames(4),
        ],
        &evidence.join("03-save.png"),
        size,
    );
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .draft
            .is_none()
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .save
            .as_ref()
            .unwrap()
            .reviewed
            .len(),
        2
    );
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .save
            .as_ref()
            .unwrap()
            .pinned
            .is_empty()
    );
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        ferrex_player_ui::domains::ui::views::components::view_search_overlay(
            &state,
        )
        .unwrap(),
    );
    ui.click(iced_test::selector::id("exploration-create"))
        .unwrap();
    assert_eq!(
        ui.into_messages()
            .filter(|m| matches!(
                m,
                DomainMessage::Ui(UiMessage::Exploration(Explore::Create))
            ))
            .count(),
        1
    );
    assert!(state.domains.ui.state.exploration.pending().is_none());
    let _ = exploration::view::is_showing(&state);
}

/// Compatibility for backend84: no inference, citation parsing, or client
/// rewriting. These are the exact bounded server-rendered attribution forms.
#[test]
#[ignore = "native advisory citation provenance in the explicit explanation surface"]
fn native_advisory_citation_compatibility() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let evidence =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&evidence).unwrap();
    let mut state = discovery_fixture();
    let original = state
        .domains
        .search
        .state
        .discovery
        .as_ref()
        .unwrap()
        .clone();
    for (mode, width) in [
        // Only a narrow card is too low for the longest reason.
        ("cited", 560.),
        ("catalog-fallback", 1620.),
        ("limited-metadata", 1620.),
    ] {
        let size = Size::new(width, 1080.);
        let mut proposal = original.clone();
        proposal.coverage = DiscoveryCoverage {
            scanned_works: 3210,
            eligible_works: 440,
            candidate_works: 98,
            complete: true,
        };
        proposal.notices.clear();
        let choice = &mut proposal.choices[0];
        let card = choice.card.as_mut().unwrap();
        let year = card.year.unwrap();
        choice.facts = vec![format!("Year: {year}")];
        choice.interpretation = match mode {
            "cited" => format!("Catalog evidence used. Release year: {year}"),
            "catalog-fallback" => format!(
                "Catalog details (model citations unavailable; thematic fit unverified). Release year: {year}"
            ),
            _ => {
                card.year = None;
                let Media::Movie(movie) = &mut card.media else {
                    unreachable!()
                };
                movie.details.release_date = None;
                movie.details.genres.clear();
                movie.details.runtime = None;
                movie.details.overview = None;
                choice.facts.clear();
                "Catalog identity verified. No usable catalog details or citations were supplied; thematic fit is unverified.".into()
            }
        };
        if mode == "cited" {
            let text = "For this science-fiction evening, the expedition into an unfamiliar landscape is the fit for mystery: its appeal is the gradual encounter with something the characters cannot explain, with curiosity carrying the recommendation more than a promise of constant action. I would place it after a lighter film in the evening, because the atmosphere reads as more unsettling and reflective; that is my interpretation of its fit for this request, while the catalog facts below provide the separate basis you can inspect, and sparse evidence means this suggestion should remain open to your judgement rather than count as a verified thematic match.";
            assert_eq!(
                text.chars().count(),
                DISCOVERY_SELECTION_RATIONALE_MAX_CHARS
            );
            choice.selection_rationale = Some(DiscoverySelectionRationale {
                caveat: None,
                basis: Vec::new(),
                evidence_handles: Vec::new(),
                version: DISCOVERY_SELECTION_RATIONALE_VERSION,
                text: text.into(),
            });
        }
        if mode != "cited" {
            proposal.notices.push("1 suggestions retained with catalog details or limited metadata because usable model citations were unavailable; thematic fit remains unverified".into());
        }
        let expected = choice.interpretation.clone();
        let group = card.id.clone();
        let retained = serde_json::to_vec(&proposal).unwrap();
        let identities: Vec<_> =
            proposal.choices.iter().map(|c| c.media_id).collect();
        state.domains.search.state.results =
            ferrex_player_ui::domains::search::SearchService::discovery_results(
                &proposal,
            );
        state.domains.search.state.discovery = Some(proposal);
        state.domains.search.state.total_results = 2;
        state.domains.search.state.loaded_groups = 2;
        state.domains.search.state.explanation_id = None;
        state.domains.search.state.reset_result_positions();
        assert_eq!(state.domains.search.state.results.len(), identities.len());
        assert_eq!(
            state.domains.search.state.results[0]
                .discovery_interpretation
                .as_deref(),
            Some(expected.as_str())
        );
        {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                size,
                ferrex_player_ui::domains::ui::views::components::view_search_overlay(
                    &state,
                )
                .unwrap(),
            );
            assert!(
                ui.find(iced_test::selector::id(format!(
                    "search-explanation:{group}"
                )))
                .is_err(),
                "prose must stay behind explicit disclosure"
            );
        }
        state = inspect_why(
            state,
            &group,
            false,
            &evidence.join(format!("{mode}.png")),
            size,
        );
        if mode == "cited" {
            // Exercise the retained inner-scroll state before a second opening.
            let key = format!("search-reading:{group}");
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                size,
                ferrex_player_ui::domains::ui::views::components::view_search_overlay(
                    &state,
                )
                .unwrap(),
            );
            let reading = ui
                .find(iced_test::selector::id(key.clone()))
                .unwrap()
                .visible_bounds()
                .unwrap();
            ui.point_at(iced::Point::new(
                reading.x + reading.width * 0.5,
                reading.y + reading.height * 0.5,
            ));
            ui.simulate([iced::Event::Mouse(
                iced::mouse::Event::WheelScrolled {
                    delta: iced::mouse::ScrollDelta::Pixels {
                        x: 0.,
                        y: -1000.,
                    },
                },
            )]);
            let messages: Vec<_> = ui.into_messages().collect();
            assert!(messages.iter().any(|m| matches!(m, DomainMessage::Search(SearchMessage::CardScrolled(k, y)) if k == &key && *y > 0.)));
            for message in messages {
                if let DomainMessage::Search(message) = message {
                    let _ = ferrex_player_ui::domains::search::update::update(
                        &mut state, message,
                    );
                }
            }
            assert!(state.domains.search.state.card_scroll_offsets[&key] > 0.);
            state = stage(
                state,
                &[Step::Frames(4)],
                &evidence.join("cited-catalog.png"),
                size,
            );
            let mut catalog = iced_test::Simulator::with_size(
                iced::Settings::default(),
                size,
                ferrex_player_ui::domains::ui::views::components::view_search_overlay(
                    &state,
                )
                .unwrap(),
            );
            let support = catalog
                .find(iced_test::selector::id(format!(
                    "search-explanation:{group}"
                )))
                .unwrap();
            assert!(
                support
                    .visible_bounds()
                    .is_some_and(|bounds| bounds.height + 0.5
                        >= support.bounds().height.min(24.0)),
                "the applied inner scroll must retain a readable catalog line"
            );
            drop(catalog);
            let _ = ferrex_player_ui::domains::search::update::update(
                &mut state,
                SearchMessage::ToggleExplanation(group.clone()),
            );
            state = inspect_why(
                state,
                &group,
                false,
                &evidence.join("cited-reopened.png"),
                size,
            );
            assert!(
                !state
                    .domains
                    .search
                    .state
                    .card_scroll_offsets
                    .contains_key(&key)
            );
        }
        assert_eq!(
            serde_json::to_vec(
                state.domains.search.state.discovery.as_ref().unwrap()
            )
            .unwrap(),
            retained
        );
        assert_eq!(
            state
                .domains
                .search
                .state
                .discovery
                .as_ref()
                .unwrap()
                .choices
                .iter()
                .map(|c| c.media_id)
                .collect::<Vec<_>>(),
            identities
        );
    }
}

/// A validated server subset with one rejected selection notice. The renderer
/// must retain catalog facts, hide unsupported explanations, and display v5
/// model reasons and caveats verbatim without changing the selected identities.
#[test]
#[ignore = "native v2/v5 model-caveat, legacy and unknown explanation presentation"]
fn native_discovery_contract_versions() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let evidence =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&evidence).unwrap();
    let mut state = discovery_fixture();
    let group = state.domains.search.state.results[0].group_id.clone();
    let identities: Vec<_> = state
        .domains
        .search
        .state
        .results
        .iter()
        .map(|row| row.group_id.clone())
        .collect();
    let generation = state.domains.search.state.generation;
    let size = Size::new(1620., 1080.);
    state.domains.search.state.discovery.as_mut().unwrap().choices[0].selection_rationale = Some(DiscoverySelectionRationale {
        caveat: None,
        basis: Vec::new(),
        evidence_handles: Vec::new(),
        version: DISCOVERY_SELECTION_RATIONALE_VERSION,
        text: "Its unresolved discoveries fit the mysterious side of this science-fiction evening.".into(),
    });
    state.domains.search.state.results =
        ferrex_player_ui::domains::search::SearchService::discovery_results(
            state.domains.search.state.discovery.as_ref().unwrap(),
        );
    for (name, version, rationale_version) in [
        ("v2", Some(2), 1),
        ("legacy", None, 1),
        ("unknown", Some(99), 1),
        ("unknown-rationale", Some(2), 99),
        ("v5-caveat", Some(5), 2),
        ("v5-catalog-fallback", Some(5), 2),
    ] {
        // This test clicks Rebuild. Advertise an available model for
        // each restored result, including after the first frame loads.
        state.domains.ui.state.exploration.pipeline_capabilities =
            Some(builder_capabilities());
        // Deliberately retain the old projected row bytes as a restored client
        // can; the view must consult the current proposal version again.
        state
            .domains
            .search
            .state
            .discovery
            .as_mut()
            .unwrap()
            .selection_contract_version = version;
        state
            .domains
            .search
            .state
            .discovery
            .as_mut()
            .unwrap()
            .choices[0]
            .selection_rationale
            .as_mut()
            .unwrap()
            .version = rationale_version;
        const MODEL_REASON: &str = "Its unresolved discoveries fit the mysterious side of this science-fiction evening.";
        const MODEL_CAVEAT: &str = "This recommendation draws on general film knowledge; the requested production technique has not been verified.";
        if version == Some(5) {
            let proposal =
                state.domains.search.state.discovery.as_mut().unwrap();
            proposal.query_plan = Some(DiscoveryQueryPlan {
                version: 4,
                explicit_filters: proposal.request.filters.clone(),
                hard_filters: proposal.request.filters.clone(),
                semantic_criteria: vec![],
                assumptions: vec![],
                recognized_clauses: vec![],
                conflicts: vec![],
                logic: None,
            });
            // Interrupted checkpoints can present the model's annotation before
            // final evaluation metadata exists; this is not a Save/Continue grant.
            proposal.evaluation = None;
            let annotation =
                proposal.choices[0].selection_rationale.as_mut().unwrap();
            annotation.basis = vec![DiscoveryRationaleBasis::ModelKnowledge];
            annotation.caveat = Some(MODEL_CAVEAT.into());
            if name == "v5-catalog-fallback" {
                proposal.choices[0].interpretation.clear();
            }
            state.domains.search.state.results =
                ferrex_player_ui::domains::search::SearchService::discovery_results(
                    proposal,
                );
            if name == "v5-catalog-fallback" {
                // A sparse restored row still has exact identity and stored
                // facts; the client must not invent a semantic support verdict.
                state.domains.search.state.results[0].year = None;
                state.domains.search.state.results[0].media_ref = None;
            }
        }
        let supported = matches!(version, Some(2 | 5));
        let reason_visible =
            matches!((version, rationale_version), (Some(2), 1) | (Some(5), 2));
        state.domains.search.state.explanation_id = Some(group.clone());
        state.domains.search.state.reset_result_positions();
        let original = serde_json::to_vec(
            state.domains.search.state.discovery.as_ref().unwrap(),
        )
        .unwrap();
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            size,
            ferrex_player_ui::domains::ui::views::components::view_search_overlay(&state)
                .unwrap(),
        );
        assert_eq!(
            ui.find(iced_test::selector::id(format!(
                "search-explanation:{group}"
            )))
            .is_ok(),
            supported && name != "v5-catalog-fallback"
        );
        assert_eq!(
            ui.find(iced_test::selector::id(format!(
                "search-selection-rationale:{group}"
            )))
            .is_ok(),
            reason_visible,
        );
        let first = if reason_visible {
            "search-selection-rationale"
        } else {
            "search-rationale-unavailable"
        };
        assert!(
            ui.find(iced_test::selector::id(format!("{first}:{group}")))
                .unwrap()
                .visible_bounds()
                .is_some()
        );
        assert!(
            ui.find(iced_test::selector::id(format!(
                "search-catalog-facts:{group}"
            )))
            .is_ok()
        );
        if name == "v5-catalog-fallback" {
            assert!(ui.find("Catalog facts are shown above.").is_ok());
            assert!(
                ui.find(iced_test::selector::id(format!(
                    "search-catalog-fallback:{group}"
                )))
                .is_ok()
            );
            assert!(ui.find("Only the catalog facts above are available; thematic fit is unverified.").is_err());
        }
        if version == Some(5) {
            assert!(
                ui.find(MODEL_REASON).is_ok(),
                "The actual model reason must reach the rendered text tree"
            );
            assert!(
                ui.find(MODEL_CAVEAT).is_ok(),
                "The actual model caveat must reach the rendered text tree"
            );
            assert!(ui.find("Includes model knowledge").is_ok());
            assert!(
                ui.find(iced_test::selector::id(format!(
                    "search-selection-caveat:{group}"
                )))
                .unwrap()
                .visible_bounds()
                .is_some(),
                "The caveat must be visible, not merely retained in the DTO"
            );
            assert!(
                ui.find("Uncertain fit").is_err(),
                "The renderer must not invent a semantic uncertainty label"
            );
        }
        assert!(ui.find(iced_test::selector::id("search-result:1")).is_ok());
        assert!(
            ui.find(iced_test::selector::id("search-result:2")).is_err(),
            "Rejected choice must not be padded back in"
        );
        if !supported {
            ui.click(iced_test::selector::id("search-rerun-discovery"))
                .unwrap();
            let messages: Vec<_> = ui.into_messages().collect();
            assert_eq!(
                messages
                    .iter()
                    .filter(|m| matches!(
                        m,
                        DomainMessage::Search(SearchMessage::Discover)
                    ))
                    .count(),
                1,
                "{name}: one explicit rebuild command after activation, got {messages:?}",
            );
            // Observe the explicit message without executing inference.
        } else {
            assert!(
                ui.find(iced_test::selector::id("search-rerun-discovery"))
                    .is_err()
            );
            drop(ui);
        }
        state = stage(
            state,
            &[Step::Frames(4)],
            &evidence.join(format!("explanation-{name}.png")),
            size,
        );
        assert_eq!(
            serde_json::to_vec(
                state.domains.search.state.discovery.as_ref().unwrap()
            )
            .unwrap(),
            original
        );
        assert_eq!(state.domains.search.state.generation, generation);
        assert_eq!(
            state
                .domains
                .search
                .state
                .results
                .iter()
                .map(|row| row.group_id.clone())
                .collect::<Vec<_>>(),
            identities
        );
    }
}

/// Real tab, keyboard and wheel events over the production view. Captures must
/// also be inspected; assertions do not establish visual acceptance.
#[test]
#[ignore = "native media tabs, retained positions and synopsis visual review"]
fn native_search_media_tabs() {
    use ferrex_core::api::types::search::*;
    use ferrex_core::player_prelude::MediaOps;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let evidence =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&evidence).unwrap();
    let mut state = grouped_fixture();
    let rows = state.domains.search.state.results.clone();
    let page = |tab: SearchMediaTab| {
        let card = |row: &SearchResponse| {
            let media = row.media_ref.clone().unwrap();
            let library_id = match &media {
                Media::Movie(m) => m.library_id,
                Media::Series(m) => m.library_id,
                Media::Season(m) => m.library_id,
                Media::Episode(m) => m.library_id,
            };
            GlobalSearchCard {
                id: media.media_id().as_uuid().to_string(),
                media_id: media.media_id(),
                library_id,
                title: row.title.clone(),
                subtitle: row.subtitle.clone(),
                year: row.year.and_then(|year| year.try_into().ok()),
                poster_iid: None,
                poster_path: None,
                media,
            }
        };
        let matched = || GlobalSearchMatch {
            tier: GlobalSearchMatchTier::FullToken,
            field: SearchField::Title,
            label: "Title match".into(),
        };
        let groups: Vec<_> = rows
            .iter()
            .filter(|r| {
                !r.is_episode_match
                    && SearchMediaTab::for_id(
                        r.media_ref.as_ref().unwrap().media_id(),
                    ) == tab
            })
            .map(|r| {
                let episodes: Vec<_> = rows
                    .iter()
                    .filter(|e| e.is_episode_match && e.group_id == r.group_id)
                    .map(|e| GlobalSearchEpisode {
                        card: card(e),
                        matched: matched(),
                    })
                    .collect();
                GlobalSearchGroup {
                    id: r.group_id.clone(),
                    card: card(r),
                    primary_match: Some(matched()),
                    total_matching_episodes: episodes.len(),
                    episodes,
                }
            })
            .collect();
        GlobalSearchResponse {
            total_groups: groups.len(),
            groups,
            next_cursor: None,
            policy_revision: 1,
            group_type: Some(tab.group_type()),
        }
    };
    let api = std::sync::Arc::new(
        ferrex_player_ui::infra::preset_stubs::TestApiService::new(
            "http://127.0.0.1:9",
        ),
    );
    api.set_content_access_snapshot(state.content_access.as_deref().cloned());
    api.set_global_search_response(page(SearchMediaTab::Movies));
    state.domains.search.service = std::sync::Arc::new(
        ferrex_player_ui::domains::search::SearchService::new(
            Some(api.clone()),
            None,
        ),
    );
    let size = Size::new(1620., 1080.);
    state = stage(
        state,
        &[
            Step::Message(DomainMessage::Search(SearchMessage::ExecuteSearch)),
            Step::Frames(4),
        ],
        &evidence.join("tabs-movies.png"),
        size,
    );
    assert!(state.domains.search.state.error.is_none());
    let original: Vec<_> = state
        .domains
        .search
        .state
        .results
        .iter()
        .map(|r| (r.group_id.clone(), r.title.clone()))
        .collect();
    assert!(original.len() >= 6);
    let generation = state.domains.search.state.generation;
    for expected in [0, 1] {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            size,
            ferrex_player_ui::domains::ui::views::components::view_search_overlay(&state)
                .unwrap(),
        );
        ui.tap_key(iced::keyboard::key::Named::ArrowDown);
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(messages.iter().any(|m| matches!(
            m,
            DomainMessage::Search(SearchMessage::SelectNext)
        )));
        for message in messages {
            if let DomainMessage::Search(message) = message {
                drop(ferrex_player_ui::domains::search::update::update(
                    &mut state, message,
                ));
            }
        }
        assert_eq!(state.domains.search.state.selected_index, Some(expected));
    }
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        ferrex_player_ui::domains::ui::views::components::view_search_overlay(
            &state,
        )
        .unwrap(),
    );
    ui.point_at(iced::Point::new(size.width - 26., size.height * 0.5));
    ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
        delta: iced::mouse::ScrollDelta::Lines { x: 0., y: -5. },
    })]);
    ui.click(iced_test::selector::id("search-tab:Series"))
        .unwrap();
    let messages: Vec<_> = ui.into_messages().collect();
    let movie_scroll = messages
        .iter()
        .filter_map(|message| match message {
            DomainMessage::Search(
                SearchMessage::ResultsScrolled(y)
                | SearchMessage::ResultsViewport { offset: y, .. },
            ) if *y > 0. => Some(*y),
            _ => None,
        })
        .last()
        .expect("wheel must move the movie grid");
    assert!(messages.iter().any(|m| matches!(
        m,
        DomainMessage::Search(SearchMessage::SetMediaTab(
            SearchMediaTab::Series
        ))
    )));
    api.set_global_search_response(page(SearchMediaTab::Series));
    state = stage(
        state,
        &messages.into_iter().map(Step::Message).collect::<Vec<_>>(),
        &evidence.join("tabs-series.png"),
        size,
    );
    assert!(state.domains.search.state.error.is_none());
    assert_eq!(state.domains.search.state.window_scroll_offset, 0.);
    assert_eq!(state.domains.search.state.results.len(), 9);
    assert!(matches!(
        state.domains.search.state.results[0].media_ref,
        Some(Media::Series(_))
    ));
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        ferrex_player_ui::domains::ui::views::components::view_search_overlay(
            &state,
        )
        .unwrap(),
    );
    assert!(
        ui.find(iced_test::selector::id("search-result:1"))
            .unwrap()
            .visible_bounds()
            .is_some()
    );
    let mut switch_tab =
        iced_test::simulator::press_key(iced::keyboard::key::Named::Tab, None);
    if let iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
        modifiers,
        ..
    }) = &mut switch_tab
    {
        *modifiers = iced::keyboard::Modifiers::CTRL;
    }
    ui.simulate([switch_tab]);
    let messages: Vec<_> = ui.into_messages().collect();
    assert!(messages.iter().any(|m| matches!(
        m,
        DomainMessage::Search(SearchMessage::SetMediaTab(
            SearchMediaTab::Movies
        ))
    )));
    state = stage(
        state,
        &messages.into_iter().map(Step::Message).collect::<Vec<_>>(),
        &evidence.join("tabs-movies-restored.png"),
        size,
    );
    assert_eq!(state.domains.search.state.selected_index, Some(1));
    assert!(
        (state.domains.search.state.window_scroll_offset - movie_scroll).abs()
            < 1.
    );
    assert!(state.domains.search.state.generation > generation);
    assert_eq!(
        state
            .domains
            .search
            .state
            .results
            .iter()
            .map(|r| (r.group_id.clone(), r.title.clone()))
            .collect::<Vec<_>>(),
        original
    );
    let requests = api.global_search_requests();
    assert_eq!(
        requests.len(),
        2,
        "returning to an admitted tab does not fetch again"
    );
    assert_eq!(requests[0].group_type, Some(GlobalSearchGroupType::Movie));
    assert_eq!(requests[1].group_type, Some(GlobalSearchGroupType::Series));
    // Authored long catalog copy exercises truncation and visible actions.
    if let Some(Media::Movie(movie)) =
        state.domains.search.state.results[0].media_ref.as_mut()
    {
        movie.details.overview = Some("A biologist joins a small expedition into a landscape where familiar life is changing into unsettling new forms. Cut off from ordinary communications, the team follows the traces of an earlier mission, compares conflicting observations, and searches for a way to understand the boundary around them. Each discovery tests their trust in one another and changes what they believe about the place they entered, while the journey home grows less certain.".into());
    }
    // Card content at larger text scale and beside-art layout; no live-window tests.
    for (name, size, scale) in [
        ("large-text", Size::new(1100., 1600.), 1.5),
        ("horizontal", Size::new(1280., 700.), 1.),
    ] {
        state.domains.search.state.reset_result_positions();
        state.domains.ui.state.scaling_context.set_user_scale(scale);
        ferrex_player_ui::domains::settings::update::refresh_scaled_runtime(
            &mut state,
        );
        state = stage(
            state,
            &[Step::Frames(4)],
            &evidence.join(format!("tabs-movies-{name}.png")),
            size,
        );
    }
}

#[test]
#[ignore = "native mixed cards, bounded episode scroll input and captured visual review"]
fn native_search_grouped_cards() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let evidence =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&evidence).unwrap();
    let mut state = grouped_fixture();
    state
        .domains
        .search
        .state
        .set_media_tab(SearchMediaTab::Series);
    let size = Size::new(1620., 1080.);
    state = stage(
        state,
        &[Step::Frames(4)],
        &evidence.join("grouped-cards.png"),
        size,
    );
    // Actual wheel input belongs to the episode viewport, not the outer grid.
    let mut simulator = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        ferrex_player_ui::domains::ui::views::components::view_search_overlay(
            &state,
        )
        .unwrap(),
    );
    let episode = simulator
        .find(iced_test::selector::id("search-result:2"))
        .unwrap()
        .visible_bounds()
        .unwrap();
    simulator.point_at(episode.center());
    simulator.simulate([iced::Event::Mouse(
        iced::mouse::Event::WheelScrolled {
            delta: iced::mouse::ScrollDelta::Lines { x: 0., y: -4. },
        },
    )]);
    let messages: Vec<_> = simulator.into_messages().collect();
    assert!(messages.iter().any(|m| matches!(m, DomainMessage::Search(SearchMessage::CardScrolled(key, y)) if key.starts_with("search-episodes:") && *y > 0.)));
    assert!(!messages.iter().any(|m| matches!(m, DomainMessage::Search(SearchMessage::ResultsScrolled(y) | SearchMessage::ResultsViewport { offset: y, .. }) if *y > 0.)));
    for message in messages {
        if let DomainMessage::Search(message) = message {
            let _ = ferrex_player_ui::domains::search::update::update(
                &mut state, message,
            );
        }
    }
    // Selection must reveal the last episode inside both nested viewports.
    state.domains.search.state.selected_index = Some(8);
    state.domains.search.state.escape_pending = true;
    let mut keyboard = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        ferrex_player_ui::domains::ui::views::components::view_search_overlay(
            &state,
        )
        .unwrap(),
    );
    keyboard.tap_key(iced::keyboard::key::Named::ArrowDown);
    let messages: Vec<_> = keyboard.into_messages().collect();
    assert!(messages.iter().any(|message| matches!(
        message,
        DomainMessage::Search(SearchMessage::SelectNext)
    )));
    for message in messages {
        if let DomainMessage::Search(message) = message {
            let _ = ferrex_player_ui::domains::search::update::update(
                &mut state, message,
            );
        }
    }
    assert_eq!(state.domains.search.state.selected_index, Some(9));
    state = stage(
        state,
        &[Step::Frames(4)],
        &evidence.join("grouped-last-episode.png"),
        size,
    );
    let mut simulator = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        ferrex_player_ui::domains::ui::views::components::view_search_overlay(
            &state,
        )
        .unwrap(),
    );
    let last = simulator
        .find(iced_test::selector::id("search-result:9"))
        .unwrap();
    assert!(
        last.visible_bounds()
            .is_some_and(|bounds| bounds.height >= last.bounds().height - 1.)
    );
    drop(simulator);
    assert!(
        state
            .domains
            .search
            .state
            .card_scroll_offsets
            .iter()
            .any(|(key, y)| key.starts_with("search-episodes:") && *y > 0.)
    );
    // These are card-only native captures, not live window/navigation retests.
    for (name, size, scale) in [
        ("narrow", Size::new(640., 1000.), 1.),
        ("large-text", Size::new(1100., 1600.), 1.5),
        ("horizontal", Size::new(1280., 700.), 1.),
    ] {
        state.domains.ui.state.scaling_context.set_user_scale(scale);
        ferrex_player_ui::domains::settings::update::refresh_scaled_runtime(
            &mut state,
        );
        state.domains.search.state.selected_index = Some(1);
        state.domains.search.state.card_scroll_offsets.clear();
        state = stage(
            state,
            &[Step::Frames(4)],
            &evidence.join(format!("grouped-{name}.png")),
            size,
        );
    }
}

#[test]
fn search_detail_hydrates_only_a_current_authorized_card() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let mut state = fixture();
    let media = state.domains.search.state.results[0]
        .media_ref
        .clone()
        .unwrap();
    let Media::Movie(movie) = &media else {
        unreachable!()
    };
    let id = MediaID::Movie(movie.id);
    state
        .domains
        .library
        .state
        .repo_accessor
        .delete(&id)
        .unwrap();
    assert!(
        state
            .domains
            .ui
            .state
            .repo_accessor
            .get_movie_yoke(&id)
            .is_err()
    );
    let authority = state.content_access.take();
    let _ = ferrex_player_ui::domains::search::update::update(
        &mut state,
        SearchMessage::SelectResult(media.clone()),
    );
    assert!(
        state
            .domains
            .ui
            .state
            .repo_accessor
            .get_movie_yoke(&id)
            .is_err()
    );
    assert_eq!(
        state.domains.search.state.presentation,
        SearchPresentation::Overlay
    );
    state.content_access = authority;
    let _ = ferrex_player_ui::domains::search::update::update(
        &mut state,
        SearchMessage::SelectResult(media),
    );
    assert!(
        state
            .domains
            .ui
            .state
            .repo_accessor
            .get_movie_yoke(&id)
            .is_ok()
    );
    // Losing verified access must also clear the suspended Search caller.
    // Back cannot resurrect the hydrated card or its original result list.
    let _ = ferrex_player_ui::common::messages::cross_domain::handle_event(
        &mut state,
        ferrex_player_ui::common::messages::CrossDomainEvent::UserLoggedOut,
    );
    assert!(state.domains.search.state.results.is_empty());
    assert!(
        state
            .domains
            .ui
            .state
            .repo_accessor
            .get_movie_yoke(&id)
            .is_err()
    );
    // No search frame was opened for a result that was never inspected.
    assert_ne!(
        format!("{:?}", state.domains.ui.state.navigation.view().top.surface),
        "Search"
    );
}

#[test]
#[ignore = "requires native WGPU renderer and isolated XDG directories"]
fn native_search_workspace_resize_last_result_and_detail_back() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let temp = tempfile::tempdir().unwrap();
    let evidence = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("evidence"));
    fs::create_dir_all(&evidence).unwrap();
    let mut state = search_fixture(SearchPresentation::Page);
    let size = Size::new(1280.0, 900.0);
    let original = state
        .domains
        .search
        .state
        .results
        .iter()
        .map(|r| r.group_id.clone())
        .collect::<Vec<_>>();
    let generation = state.domains.search.state.generation;
    let depth = (state.domains.ui.state.navigation.depth() as usize - 1);
    let count = original.len();
    let mut steps = vec![Step::Input("type tab")];
    steps.extend((1..count).map(|_| {
        Step::Message(DomainMessage::Search(SearchMessage::SelectNext))
    }));
    steps.push(Step::Frames(12));
    state = stage(state, &steps, &evidence.join("01-search-last.png"), size);
    assert_eq!(state.domains.search.state.selected_index, Some(count - 1));
    assert_last_visible(&state, size);
    // Clicking back into the query must make j/k ordinary text again, even
    // while the previous result selection is retained for orientation.
    {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            size,
            ferrex_player_ui::domains::ui::views::components::view_search_overlay(&state)
                .unwrap(),
        );
        ui.click(iced_test::selector::id(
            ferrex_player_ui::domains::ui::windows::focus::SEARCH_WINDOW_INPUT_ID,
        ))
        .unwrap();
        ui.typewrite("jk");
        ui.tap_key(iced::keyboard::key::Named::Enter);
        let mut discover = iced_test::simulator::press_key(
            iced::keyboard::key::Named::Enter,
            None,
        );
        if let iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
            modifiers,
            ..
        }) = &mut discover
        {
            *modifiers = iced::keyboard::Modifiers::CTRL;
        }
        ui.simulate([discover]);
        ui.click(iced_test::selector::id("search-lookup-action"))
            .unwrap();
        assert!(
            ui.find(iced_test::selector::id("search-discover-action"))
                .is_err()
        );
        assert!(
            ui.find(iced_test::selector::id("collection-build-action"))
                .is_err()
        );
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(messages.iter().any(|message| matches!(
            message,
            DomainMessage::Search(SearchMessage::ExecuteSearch)
        )));
        assert_eq!(
            messages
                .iter()
                .filter(|message| matches!(
                    message,
                    DomainMessage::Search(SearchMessage::Discover)
                ))
                .count(),
            0,
            "typing, Enter and modified Enter in Search must never start a collection"
        );
        assert!(messages.iter().any(|message| matches!(
            message,
            DomainMessage::Search(SearchMessage::QueryFocused)
        )));
        assert!(messages.iter().any(|message| matches!(
            message,
            DomainMessage::Search(SearchMessage::UpdateQuery(value)) if value.ends_with('k')
        )));
        assert!(!messages.iter().any(|message| matches!(
            message,
            DomainMessage::Search(
                SearchMessage::SelectNext | SearchMessage::SelectPrevious
            )
        )));
    }
    let before = state.domains.search.state.clone();
    let media = before.results.last().unwrap().media_ref.clone().unwrap();
    // A server result must navigate even when no library batch contains it.
    let Media::Movie(movie) = &media else {
        unreachable!()
    };
    let id = MediaID::Movie(movie.id);
    state
        .domains
        .library
        .state
        .repo_accessor
        .delete(&id)
        .unwrap();
    assert!(
        state
            .domains
            .ui
            .state
            .repo_accessor
            .get_movie_yoke(&id)
            .is_err()
    );
    state = stage(
        state,
        &[
            Step::Message(DomainMessage::Search(SearchMessage::SelectResult(
                media,
            ))),
            Step::Frames(12),
        ],
        &evidence.join("02-detail.png"),
        size,
    );
    assert!(matches!(
        state.domains.ui.state.view,
        ViewState::MovieDetail { .. }
    ));
    assert_eq!(state.domains.search.state.query, before.query);
    state = stage(
        state,
        &[
            Step::Message(DomainMessage::Ui(
                UiShellMessage::NavigateBack.into(),
            )),
            Step::Frames(4),
        ],
        &evidence.join("03-exact-return.png"),
        size,
    );
    assert_eq!(
        (state.domains.ui.state.navigation.depth() as usize - 1),
        depth
    );
    assert_eq!(
        state.domains.search.state.presentation,
        SearchPresentation::Page
    );
    assert_eq!(
        state.domains.search.state.selected_index,
        before.selected_index
    );
    assert!(
        (state.domains.search.state.window_scroll_offset
            - before.window_scroll_offset)
            .abs()
            < 1.0
    );
    assert_last_visible(&state, size);

    // A separate builder workspace can receive a final choice without a card.
    state.domains.ui.state.search_sessions.workspace =
        ferrex_player_ui::domains::ui::search_sessions::Workspace::Builder;
    for row in &mut state.domains.search.state.results {
        row.discovery_interpretation = Some("A considered suggestion with room to inspect the complete explanation. This deliberately long interpretation must wrap naturally instead of being clipped by a fixed-height result widget.".repeat(2));
        row.discovery_facts =
            vec!["Catalog fact, separate from interpretation".into()];
    }
    state.domains.search.state.results.push(SearchResponse {
        media_ref: None, title: "The final returned suggestion".into(), subtitle: Some("Details unavailable".into()),
        year: None, poster_url: None, match_label: "Draft pick".into(), group_id: "missing-card-last".into(),
        search_match: None,
        is_episode_match: false, discovery_facts: vec!["A retained server-grounded fact".into()],
        discovery_interpretation: Some("This result stays inspectable even without its hydrated media card.".into()),
        discovery_selection_rationale: None,
        match_field: SearchField::Title, library_id: None,
    });
    let search = &mut state.domains.search.state;
    search.selected_index = Some(search.results.len() - 1);
    search.window_scroll_offset = 0.0;
    search.discovery = Some(DiscoveryProposal {
        query_plan: None,
        evaluation: None,
        eligibility: None,
        selection_contract_version: Some(2),
        id: uuid::Uuid::new_v4(),
        run_id: uuid::Uuid::new_v4(),
        owner_id: uuid::Uuid::new_v4(),
        server_id: uuid::Uuid::new_v4(),
        policy_revision: 1,
        corpus_revision: 1,
        request: DiscoveryRequest {
            pipeline: Default::default(),
            request_id: uuid::Uuid::new_v4(),
            prompt: search.query.clone(),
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
        coverage: DiscoveryCoverage {
            candidate_works: 24,
            ..Default::default()
        },
        choices: search
            .results
            .iter()
            .map(|r| DiscoveryChoice {
                selection_rationale: None,
                uncertain: None,
                card: None,
                media_id: MediaID::Movie(MovieID(uuid::Uuid::new_v4())),
                title: r.title.clone(),
                evidence_reference: r.group_id.clone(),
                facts: r.discovery_facts.clone(),
                interpretation: r
                    .discovery_interpretation
                    .clone()
                    .unwrap_or_default(),
            })
            .collect(),
        notices: vec![],
        model: NEMOTRON_MODEL.into(),
    });
    let retained = search
        .results
        .iter()
        .map(|r| r.group_id.clone())
        .collect::<Vec<_>>();
    state.domains.search.state.selected_index = Some(0);
    state.domains.search.state.window_scroll_offset = 0.0;
    state = stage(
        state,
        &[Step::Frames(20)],
        &evidence.join("04-discover-overview.png"),
        Size::new(2560.0, 1440.0),
    );
    state.domains.search.state.selected_index = Some(retained.len() - 1);
    for (name, size, scale) in [
        ("04-discover-minimum", Size::new(400.0, 360.0), 1.0),
        ("04-discover-narrow", Size::new(640.0, 800.0), 1.0),
        ("05-discover-short", Size::new(2560.0, 720.0), 1.0),
        ("06-discover-large-text", Size::new(1280.0, 1440.0), 1.5),
        ("07-discover-4k", Size::new(3840.0, 2160.0), 1.0),
    ] {
        state.domains.ui.state.scaling_context.set_user_scale(scale);
        ferrex_player_ui::domains::settings::update::refresh_scaled_runtime(
            &mut state,
        );
        state = stage(
            state,
            &[Step::Frames(12)],
            &evidence.join(format!("{name}.png")),
            size,
        );
        assert_last_visible(&state, size);
        assert_eq!(
            state.domains.search.state.generation, generation,
            "resize cannot issue a new request"
        );
        assert_eq!(
            state
                .domains
                .search
                .state
                .results
                .iter()
                .map(|r| r.group_id.clone())
                .collect::<Vec<_>>(),
            retained
        );
    }
}

/// Real pointer/text input against production Iced views with an explicitly
/// scripted authorized snapshot. API persistence and runtime quality have
/// separate acceptance gates; no provider or production server is contacted.
fn inspect_why(
    state: State,
    group: &str,
    fallback: bool,
    path: &Path,
    size: Size,
) -> State {
    let retained = review_decisions(&state);
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        ferrex_player_ui::domains::ui::views::components::view_search_overlay(
            &state,
        )
        .unwrap(),
    );
    let why = format!("search-why:{group}");
    if ui
        .find(iced_test::selector::id(why.clone()))
        .unwrap()
        .visible_bounds()
        .is_none()
        && state
            .domains
            .search
            .state
            .results
            .iter()
            .any(|row| row.group_id == group)
    {
        // A completed child retains the parent's outer reading position. Reveal
        // its main card with real wheel input before clicking the new reason.
        ui.point_at(iced::Point::new(size.width - 26., size.height * 0.5));
        ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
            delta: iced::mouse::ScrollDelta::Pixels { x: 0., y: 10000. },
        })]);
    }
    ui.click(iced_test::selector::id(why)).unwrap();
    let mut steps: Vec<_> = ui.into_messages().map(Step::Message).collect();
    steps.push(Step::Frames(4));
    let state = stage(state, &steps, path, size);
    assert_eq!(
        state.domains.search.state.explanation_id.as_deref(),
        Some(group)
    );
    assert_eq!(
        review_decisions(&state),
        retained,
        "Disclosure must not alter proposal bytes or reviewed decisions"
    );
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        ferrex_player_ui::domains::ui::views::components::view_search_overlay(
            &state,
        )
        .unwrap(),
    );
    let rationale = state
        .domains
        .search
        .state
        .results
        .iter()
        .find(|row| row.group_id == group)
        .and_then(|row| state.domains.search.state.selection_rationale(row));
    let first = if rationale.is_some() {
        "search-selection-rationale"
    } else {
        "search-rationale-unavailable"
    };
    assert!(
        ui.find(iced_test::selector::id(format!("{first}:{group}")))
            .unwrap()
            .visible_bounds()
            .is_some(),
        "the reason or its explicit absence starts visibly"
    );
    let prefix = if fallback {
        "search-catalog-fallback"
    } else {
        "search-explanation"
    };
    let support = format!("{prefix}:{group}");
    let target = ui.find(iced_test::selector::id(support.clone())).unwrap();
    let minimum_height = target.bounds().height.min(24.0);
    // Nested f32 viewport intersections may shave a fraction of a pixel from
    // a bottom-aligned line; still require a full readable line, not a sliver.
    let mut scroll_diagnostics = None;
    if !target
        .visible_bounds()
        .is_some_and(|bounds| bounds.height + 0.5 >= minimum_height)
    {
        let reading_target = ui
            .find(iced_test::selector::id(format!("search-reading:{group}")))
            .unwrap();
        let reading = reading_target.visible_bounds().unwrap();
        ui.point_at(iced::Point::new(
            reading.x + reading.width * 0.5,
            reading.y + reading.height * 0.5,
        ));
        let status = ui.simulate([iced::Event::Mouse(
            iced::mouse::Event::WheelScrolled {
                delta: iced::mouse::ScrollDelta::Pixels { x: 0., y: -1000. },
            },
        )]);
        scroll_diagnostics = Some((
            reading_target,
            status,
            ui.find(iced_test::selector::id(format!("search-reading:{group}")))
                .unwrap(),
        ));
    }
    let reached = ui.find(iced_test::selector::id(support)).unwrap();
    if scroll_diagnostics.is_some() {
        eprintln!(
            "Catalog scroll geometry: before={target:?}; after={reached:?}; scroll={scroll_diagnostics:?}"
        );
    }
    assert!(
        reached
            .visible_bounds()
            .is_some_and(|bounds| bounds.height + 0.5 >= minimum_height),
        "Catalog line not readable: before={target:?}; after={reached:?}; scroll={scroll_diagnostics:?}"
    );
    if scroll_diagnostics.is_some() {
        // The inner scroll offset belongs to the widget tree. Rebuilding a
        // State-only stage resets it, so snapshot this exact interacted tree.
        let theme =
            ferrex_player_ui::domains::ui::theme::MediaServerTheme::theme_for_state(
                &state, None,
            );
        let catalog_path = path.with_file_name(format!(
            "{}-catalog-retained.png",
            path.file_stem().unwrap().to_string_lossy()
        ));
        for frame in 0..4 {
            let snapshot = ui.snapshot(&theme).unwrap();
            if frame == 3 {
                // Export the actual native frame; pixel equality is not an
                // assertion about cosmetics or metadata/query correctness.
                let _ = snapshot.matches_image(&catalog_path).unwrap();
            } else {
                std::thread::sleep(std::time::Duration::from_millis(800));
            }
        }
    }
    drop(ui);
    assert_eq!(review_decisions(&state), retained);
    state
}

/// A reviewed draft owns a revision-bound disclosure, separate from the
/// inline catalog fallback used by a historical result without a journal.
fn inspect_review_reason(
    state: State,
    media: MediaID,
    expected: Option<&str>,
    path: &Path,
    size: Size,
) -> State {
    use ferrex_player_ui::domains::ui::exploration::{
        presentation::why, view::why as panel,
    };
    let retained = review_decisions(&state);
    let target =
        why::target(&state, media).expect("displayed choice or alternative");
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        ferrex_player_ui::domains::ui::views::components::view_search_overlay(
            &state,
        )
        .unwrap(),
    );
    let trigger = panel::trigger_id(&target);
    let button = ui.find(iced_test::selector::id(trigger.clone())).unwrap();
    if button
        .visible_bounds()
        .is_none_or(|visible| visible.height + 0.5 < button.bounds().height)
    {
        // A child preview can retain a lower reading position from its parent.
        ui.point_at(iced::Point::new(size.width - 26., size.height * 0.5));
        ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
            delta: iced::mouse::ScrollDelta::Pixels {
                x: 0.,
                y: size.height * 0.45 - button.bounds().y,
            },
        })]);
    }
    ui.click(iced_test::selector::id(trigger)).unwrap();
    let mut steps: Vec<_> = ui.into_messages().map(Step::Message).collect();
    steps.push(Step::Frames(4));
    let mut state = stage(state, &steps, path, size);
    let evidence =
        why::evidence(&state).expect("actual Why control opens this result");
    assert_eq!(evidence.target, &target);
    assert_eq!(evidence.rationale.map(|r| r.text.as_str()), expected);
    assert!(state.domains.ui.state.exploration.presentation.why.pinned());
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        ferrex_player_ui::domains::ui::views::components::view_search_overlay(
            &state,
        )
        .unwrap(),
    );
    let visible = ui
        .find(iced_test::selector::id(panel::panel_id(&target)))
        .unwrap()
        .visible_bounds()
        .unwrap();
    assert!(visible.width > 200. && visible.height > 80.);
    let catalog = ui.find("Catalog").unwrap();
    assert!(
        catalog.visible_bounds().is_some(),
        "catalog context must stay readable"
    );
    if let Some(reason) = expected {
        assert!(ui.find(reason).unwrap().visible_bounds().is_some());
    }
    ui.click(iced_test::selector::id(panel::close_id(&target)))
        .unwrap();
    for message in ui.into_messages().collect::<Vec<_>>() {
        drop(crate::update::update(&mut state, message));
    }
    assert!(why::evidence(&state).is_none());
    assert_eq!(
        review_decisions(&state),
        retained,
        "inspection cannot change membership"
    );
    state
}

fn review_decisions(state: &State) -> Vec<u8> {
    let e = &state.domains.ui.state.exploration;
    let journal = e.journal.as_ref();
    serde_json::to_vec(&(
        &state.domains.search.state.discovery,
        &e.current,
        &e.preview,
        // A non-reviewed fixture may initialize an empty journal on startup;
        // compare actual decisions, including every pending membership write.
        journal.map_or(&[][..], |j| j.keeps.as_slice()),
        journal.map_or(&[][..], |j| j.excluded.as_slice()),
        journal.map_or(&[][..], |j| j.additions.as_slice()),
        journal.and_then(|j| j.save.as_ref()),
        journal.and_then(|j| j.draft.as_ref()),
        journal.and_then(|j| j.pending.as_ref()),
    ))
    .unwrap()
}

#[test]
#[ignore = "native reliability interpretation, considered pool and exact review"]
fn native_reliability_reviewed_membership() {
    use ferrex_core::api::types::semantic_discovery::{
        DiscoveryComparisonProfile, DiscoveryComparisonRequest,
        DiscoveryComparisonResult, DiscoveryConsideredSort,
    };
    use ferrex_player_ui::domains::ui::exploration::{
        self, Message as Explore,
    };
    use uuid::Uuid;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let evidence =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&evidence).unwrap();
    let mut state = reviewed_fixture();
    let size = Size::new(1620., 1080.);
    let current = state.domains.ui.state.exploration.current.as_mut().unwrap();
    let proposal = current.record.proposal.as_mut().unwrap();
    proposal.selection_contract_version = Some(3);
    proposal.coverage = DiscoveryCoverage {
        scanned_works: 5,
        eligible_works: 5,
        candidate_works: 5,
        complete: true,
    };
    proposal.query_plan = Some(DiscoveryQueryPlan {
        logic: Some(serde_json::from_value(serde_json::json!({
            "deterministic_filters": [{
                "id": "catalog_scifi", "expression": {
                    "op": "predicate", "predicate": {
                        "op": "in", "field": "genre",
                        "values": [{"type": "text", "value": "Science Fiction"},
                            {"type": "text", "value": "Thriller"}]
                    }
                }
            }],
            "expression": {"op": "any", "expressions": [
                {"op": "filter", "id": "catalog_scifi"},
                {"op": "criterion", "id": "evening_fit"}
            ]},
            "clause_mappings": [
                {"clause": "Science Fiction or Thriller", "filter_ids": ["catalog_scifi"], "criterion_ids": []},
                {"clause": "a lighter or more mysterious evening", "filter_ids": [], "criterion_ids": ["evening_fit"]}
            ],
            "classification_disposition": "mixed"
        })).unwrap()),
        version: 2,
        hard_filters: Default::default(),
        explicit_filters: Default::default(),
        semantic_criteria: vec![DiscoverySemanticCriterion {
                    research_recipe: None,
            scope: String::new(),
            positive_criteria: Vec::new(),
            negative_criteria: Vec::new(),
            required_fields: Vec::new(),
            id: "evening_fit".into(),
            question:
                "Does this film offer a lighter or more mysterious science-fiction evening?"
                    .into(),
        }],
        recognized_clauses: vec![],
        conflicts: vec![],
        assumptions: vec![DiscoveryAssumption {
            id: "mood".into(),
            interpretation:
                "A varied evening with lighter and more mysterious films."
                    .into(),
        }],
    });
    proposal.evaluation = Some(DiscoveryEvaluationSnapshot {
        version: 1,
        revision: "native-evidence-v1".into(),
        query_plan_revision:
            ferrex_core::application::lab_selection::canonical_hash(
                proposal.query_plan.as_ref().unwrap(),
            )
            .unwrap(),
        evaluated_count: 5,
        classified_count: 3,
        inspected_count: 2,
        complete: true,
        partial_reason: None,
    });
    proposal
        .query_plan
        .as_ref()
        .unwrap()
        .logic
        .as_ref()
        .unwrap()
        .validate(&proposal.query_plan.as_ref().unwrap().semantic_criteria)
        .unwrap();
    proposal.request.pipeline = Default::default();
    let first = &proposal.choices[0];
    proposal.candidates.push(DiscoveryEvidence {
        reference: first.evidence_reference.clone(),
        library_id: first.card.as_ref().unwrap().library_id,
        metadata: ferrex_core::api::types::lab::SnapshotRow {
            media_id: first.media_id,
            title: first.title.clone(),
            year: first.card.as_ref().unwrap().year.map(i32::from),
            genres: vec!["Science Fiction".into()],
            summary: None,
            runtime_minutes: None,
            available: true,
            synthetic_fields: vec![],
        },
        metadata_hash: "scripted-native-catalog-packet".into(),
        sources: vec!["Authorized native fixture catalog".into()],
        watch_context: None,
        supplement: None,
        details: Some(DiscoveryEvidenceDetails {
            version: 1,
            deterministic_match: true,
            matched_filter_facts: vec!["Genre: Science Fiction".into()],
            ..Default::default()
        }),
    });
    proposal.choices[0].uncertain = Some(false);
    const PARENT_REASON: &str = "The expedition into a changing environment fits the mysterious side of this science-fiction evening. I would treat it as the more unsettling option.";
    const CHILD_REASON: &str = "The expedition's unresolved discoveries fit your request for more mystery. This is the comparison's more unsettling pick.";
    proposal.choices[0].selection_rationale =
        Some(DiscoverySelectionRationale {
            caveat: None,
            basis: Vec::new(),
            evidence_handles: Vec::new(),
            version: DISCOVERY_SELECTION_RATIONALE_VERSION,
            text: PARENT_REASON.into(),
        });
    // An otherwise valid main pick retains Why even without supplied rationale.
    proposal.choices[1].interpretation.clear();
    proposal.choices[1].facts.clear();
    current.rule.pipeline = Default::default();
    let selected: Vec<_> =
        proposal.choices.iter().map(|c| c.media_id).collect();
    let mut items = vec![];
    for media in state
        .domains
        .library
        .state
        .repo_accessor
        .get_all_media()
        .unwrap()
    {
        let Media::Movie(movie) = &media else {
            continue;
        };
        let media_id = MediaID::Movie(movie.id);
        if selected.contains(&media_id) {
            continue;
        }
        let year = movie
            .details
            .release_date
            .as_deref()
            .and_then(|date| date.get(..4))
            .and_then(|value| value.parse::<i32>().ok());
        let card = ferrex_core::api::types::search::GlobalSearchCard {
            id: movie.id.to_string(),
            media_id,
            library_id: movie.library_id,
            title: movie.title.to_string(),
            subtitle: Some("Movie".into()),
            year: year.map(|year| year as u16),
            poster_iid: movie.details.primary_poster_iid,
            poster_path: None,
            media: media.clone(),
        };
        // Scripted decisions and matched-fact text exercise native rendering;
        // this is not a factual query/classifier receipt for the donor movies.
        let probability = match items.len() {
            0 => Some(0.82),
            2 => Some(0.67),
            _ => None,
        };
        let hash = format!("native-evidence-{media_id}");
        items.push(DiscoveryConsideredCandidate {
            matched_filter_facts: if items.len() == 1 {
                vec!["Genre: Thriller".into()]
            } else {
                vec![]
            },
            deterministic_match: items.len() == 1,
            media_id,
            title: movie.title.to_string(),
            year,
            card: Some(card),
            evidence_hash: hash.clone(),
            judgment: probability.map(|value| DiscoveryClassifierJudgment {
                version: 1,
                media_id,
                query_plan_version: proposal
                    .query_plan
                    .as_ref()
                    .unwrap()
                    .version,
                model_snapshot: "native-fixture".into(),
                rubric_revision: "1".into(),
                evidence_hash: hash,
                match_probability: Some(value),
                evidence_sufficient: None,
                raw: serde_json::json!({}),
                usage: serde_json::json!({}),
                calibrated: false,
            }),
            estimated_match_probability: probability,
            classified: items.len() != 1,
            inspected: false,
            selected: false,
            uncertain: items.len() != 1,
            rank: items.len(),
        });
        if items.len() == 3 {
            break;
        }
    }
    assert_eq!(items.len(), 3);
    let added_ids: Vec<_> = items.iter().map(|c| c.media_id).collect();
    let current = state.domains.ui.state.exploration.current.as_ref().unwrap();
    let page = DiscoveryConsideredPage {
        version: 1,
        proposal_id: current.record.proposal_id,
        proposal_revision: current.proposal_revision.clone().unwrap(),
        evidence_revision: "native-evidence-v1".into(),
        items,
        next_cursor: None,
        total: 5,
    };
    state.domains.search.state.results =
        ferrex_player_ui::domains::search::SearchService::discovery_results(
            current.record.proposal.as_ref().unwrap(),
        );
    state.domains.search.state.discovery = current.record.proposal.clone();
    for item in &page.items {
        state
            .domains
            .ui
            .state
            .exploration
            .considered_cards
            .insert(item.media_id, item.clone());
    }
    state.domains.ui.state.exploration.considered = Some(page);
    state.domains.ui.state.exploration.project_considered();
    // The historical drawer bit stays false: these are automatically inline.
    assert!(
        !state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .considered_open
    );
    let options = format!(
        "click \"Options · {} titles\"",
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .requested_count
    );
    state = stage(
        state,
        &[
            Step::Input(&options),
            Step::Frames(4),
            Step::Input("click \"Hosted model\""),
            Step::Frames(4),
            Step::Input("click \"Options\""),
            Step::Frames(4),
        ],
        &evidence.join("01-main-picks.png"),
        size,
    );
    assert!(!state.domains.ui.state.exploration.build_options_open);
    assert!(state.domains.ui.state.exploration.pending().is_none());
    state = inspect_review_reason(
        state,
        selected[0],
        Some(PARENT_REASON),
        &evidence.join("01a-main-why.png"),
        size,
    );
    state = inspect_review_reason(
        state,
        selected[1],
        None,
        &evidence.join("01b-main-catalog-fallback.png"),
        size,
    );
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        ferrex_player_ui::domains::ui::views::components::view_search_overlay(
            &state,
        )
        .unwrap(),
    );
    let primary = ui
        .find(iced_test::selector::id("search-result:0"))
        .unwrap()
        .bounds();
    let secondary = ui
        .find(iced_test::selector::id(format!(
            "considered-candidate:{}",
            added_ids[0]
        )))
        .unwrap()
        .bounds();
    assert_eq!(
        primary.width, secondary.width,
        "both sections use the actual production card measure"
    );
    assert_eq!(
        primary.height, secondary.height,
        "both sections use the actual production card height"
    );
    let divider = ui
        .find(iced_test::selector::id("discovery-considered-pool"))
        .unwrap()
        .bounds();
    assert!(
        divider.y > primary.y + primary.height,
        "alternatives follow the main picks"
    );
    ui.point_at(iced::Point::new(size.width - 26., size.height * 0.5));
    ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
        delta: iced::mouse::ScrollDelta::Pixels {
            x: 0.,
            y: -(divider.y - 210.).max(0.),
        },
    })]);
    let messages: Vec<_> = ui.into_messages().collect();
    assert!(messages.iter().any(|message| matches!(message, DomainMessage::Search(SearchMessage::ResultsScrolled(y) | SearchMessage::ResultsViewport { offset: y, .. }) if *y > 0.)));
    let mut steps: Vec<_> = messages.into_iter().map(Step::Message).collect();
    steps.push(Step::Frames(4));
    state = stage(
        state,
        &steps,
        &evidence.join("02-inline-alternatives.png"),
        size,
    );
    state = inspect_review_reason(
        state,
        added_ids[0],
        None,
        &evidence.join("02a-alternative-why.png"),
        size,
    );
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .additions
            .is_empty()
    );
    // Pointer input reaches the secondary card's explicit Add control. Viewing
    // and scrolling alone did not include any alternative in reviewed membership.
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        ferrex_player_ui::domains::ui::views::components::view_search_overlay(
            &state,
        )
        .unwrap(),
    );
    assert!(
        ui.find("Model estimate · 82% fit")
            .unwrap()
            .visible_bounds()
            .is_some()
    );
    assert!(
        ui.find(iced_test::selector::id(format!(
            "considered-confidence:{}",
            added_ids[0]
        )))
        .unwrap()
        .visible_bounds()
        .is_some()
    );
    ui.click(iced_test::selector::id(format!(
        "considered-add:{}",
        added_ids[0]
    )))
    .unwrap();
    let mut steps: Vec<_> = ui.into_messages().map(Step::Message).collect();
    steps.push(Step::Frames(4));
    state = stage(
        state,
        &steps,
        &evidence.join("03-explicit-addition.png"),
        size,
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .additions,
        [added_ids[0]]
    );
    state = stage(
        state,
        &[
            Step::Input("click \"Refine\""),
            Step::Input("type \"A little more mysterious\""),
            Step::Frames(4),
        ],
        &evidence.join("04-refine.png"),
        size,
    );
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .draft
            .as_ref()
            .unwrap()
            .instruction
            .contains("mysterious")
    );
    state = stage(
        state,
        &[
            Step::Input("type escape"),
            Step::Input("click \"Review\""),
            Step::Frames(4),
        ],
        &evidence.join("05-reviewed-save.png"),
        size,
    );
    let reviewed = &state
        .domains
        .ui
        .state
        .exploration
        .journal
        .as_ref()
        .unwrap()
        .save
        .as_ref()
        .unwrap()
        .reviewed;
    assert_eq!(
        reviewed,
        &selected
            .iter()
            .chain(&added_ids[..1])
            .copied()
            .collect::<Vec<_>>()
    );
    assert_eq!(reviewed.len(), 3);
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .save
            .as_ref()
            .unwrap()
            .pinned
            .is_empty()
    );
    // Save dispatch is observed through real input; it is deliberately not
    // executed against a live server in this native fixture.
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        ferrex_player_ui::domains::ui::views::components::view_search_overlay(
            &state,
        )
        .unwrap(),
    );
    ui.click(iced_test::selector::id("exploration-create"))
        .unwrap();
    assert_eq!(
        ui.into_messages()
            .filter(|message| matches!(
                message,
                DomainMessage::Ui(UiMessage::Exploration(Explore::Create))
            ))
            .count(),
        1
    );
    let _ = exploration::view::is_showing(&state);
    // A completed child preview loads its own stored pool without an opening
    // gesture. Different scripted estimates on shared IDs stress cache binding;
    // they are presentation fixtures, not live model or classifier receipts.
    let _ = exploration::update(&mut state, Explore::CloseSave);
    let parent = state
        .domains
        .ui
        .state
        .exploration
        .current
        .as_ref()
        .unwrap()
        .clone();
    let parent_members: Vec<_> = parent
        .record
        .proposal
        .as_ref()
        .unwrap()
        .choices
        .iter()
        .map(|choice| choice.media_id)
        .chain(
            state
                .domains
                .ui
                .state
                .exploration
                .journal
                .as_ref()
                .unwrap()
                .additions
                .iter()
                .copied(),
        )
        .collect();
    let mut child = parent.clone();
    child.request_id = Uuid::now_v7();
    child.record.proposal_id = Uuid::now_v7();
    child.proposal_revision = Some("native-child-proposal-v1".into());
    let child_proposal = child.record.proposal.as_mut().unwrap();
    child_proposal.id = child.record.proposal_id;
    child_proposal.request.request_id = child.request_id;
    child_proposal.choices[0].selection_rationale =
        Some(DiscoverySelectionRationale {
            caveat: None,
            basis: Vec::new(),
            evidence_handles: Vec::new(),
            version: DISCOVERY_SELECTION_RATIONALE_VERSION,
            text: CHILD_REASON.into(),
        });
    child_proposal.model =
        ferrex_core::api::types::semantic_discovery::LUNA_COMPARISON_MODEL
            .into();
    child_proposal.evaluation.as_mut().unwrap().revision =
        "native-child-evidence-v1".into();
    child.comparison = Some(DiscoveryComparisonResult {
        request: DiscoveryComparisonRequest {
            request_id: child.request_id,
            base_proposal_id: parent.record.proposal_id,
            base_revision: parent.proposal_revision.clone().unwrap(),
            profile: DiscoveryComparisonProfile::Hosted,
        },
        evidence_revision: "native-scripted-frozen-packet".into(),
        requested_model: child_proposal.model.clone(),
        actual_model: Some(child_proposal.model.clone()),
        elapsed_ms: Some(20),
        accounted_tokens: 0,
        usage_known: true,
        provider_requests: 0,
    });
    let mut child_page = state
        .domains
        .ui
        .state
        .exploration
        .considered
        .as_ref()
        .unwrap()
        .clone();
    child_page.proposal_id = child.record.proposal_id;
    child_page.proposal_revision = child.proposal_revision.clone().unwrap();
    child_page.evidence_revision = "native-child-evidence-v1".into();
    child_page.items[2].estimated_match_probability = Some(0.12);
    child_page.items[2]
        .judgment
        .as_mut()
        .unwrap()
        .match_probability = Some(0.12);
    let api = std::sync::Arc::new(
        ferrex_player_ui::infra::testing::TestApiService::new(
            &state.server_url,
        ),
    );
    let snapshot =
        ferrex_player_ui::common::messages::ContentTaskAuthority::capture(
            &state,
        )
        .unwrap()
        .snapshot
        .unwrap();
    api.set_content_access_snapshot(Some(snapshot.snapshot().clone()));
    api.set_discovery_considered_page(
        child.record.proposal_id,
        None,
        DiscoveryConsideredSort::Relevance,
        child_page,
    );
    state.api_service = api.clone();
    state.domains.ui.state.exploration.preview = Some(child.clone());
    state
        .domains
        .ui
        .state
        .exploration
        .journal
        .as_mut()
        .unwrap()
        .preview_request = Some(child.request_id);
    state = stage(
        state,
        &[
            Step::Message(exploration::message(Explore::Resume)),
            Step::Frames(4),
        ],
        &evidence.join("06-child-preview-loaded.png"),
        size,
    );
    assert!(
        state.domains.search.state.explanation_id.is_none(),
        "child evidence starts undisclosed even for overlapping identities"
    );
    let e = &state.domains.ui.state.exploration;
    assert_eq!(
        e.displayed_considered_page().unwrap().proposal_id,
        child.record.proposal_id
    );
    assert_eq!(
        e.displayed_considered_card(added_ids[2])
            .unwrap()
            .estimated_match_probability,
        Some(0.12)
    );
    assert_eq!(
        e.considered_cards
            .get(&added_ids[2])
            .unwrap()
            .estimated_match_probability,
        Some(0.67)
    );
    assert_eq!(
        e.current.as_ref().unwrap().record.proposal_id,
        parent.record.proposal_id
    );
    assert_eq!(e.journal.as_ref().unwrap().additions, [added_ids[0]]);
    let row = &state.domains.search.state.results[0];
    assert_eq!(
        state.domains.search.state.selection_rationale(row),
        Some(CHILD_REASON)
    );
    state = inspect_review_reason(
        state,
        selected[0],
        Some(CHILD_REASON),
        &evidence.join("06b-child-selection-reason.png"),
        size,
    );
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        ferrex_player_ui::domains::ui::views::components::view_search_overlay(
            &state,
        )
        .unwrap(),
    );
    assert!(
        ui.find(iced_test::selector::id("discovery-considered-pool"))
            .is_ok()
    );
    let target = ui
        .find(iced_test::selector::id(format!(
            "considered-add:{}",
            added_ids[2]
        )))
        .unwrap()
        .bounds();
    ui.point_at(iced::Point::new(size.width - 26., size.height * 0.5));
    ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
        delta: iced::mouse::ScrollDelta::Pixels {
            x: 0.,
            y: -(target.y - size.height * 0.65).max(0.),
        },
    })]);
    assert!(
        ui.find(iced_test::selector::id(format!(
            "considered-confidence:{}",
            added_ids[2]
        )))
        .unwrap()
        .visible_bounds()
        .is_some()
    );
    ui.click(iced_test::selector::id(format!(
        "considered-add:{}",
        added_ids[2]
    )))
    .unwrap();
    let messages: Vec<_> = ui.into_messages().collect();
    assert!(
        !messages.iter().any(|message| matches!(
            message,
            DomainMessage::Ui(UiMessage::Exploration(Explore::AddConsidered(
                _
            )))
        )),
        "preview cards cannot change accepted membership"
    );
    let mut steps: Vec<_> = messages.into_iter().map(Step::Message).collect();
    steps.push(Step::Frames(4));
    state = stage(
        state,
        &steps,
        &evidence.join("06-child-preview-alternatives.png"),
        size,
    );
    state = inspect_review_reason(
        state,
        added_ids[2],
        None,
        &evidence.join("06a-child-alternative-why.png"),
        size,
    );
    let _ = exploration::update(&mut state, Explore::AddConsideredPage);
    let membership: Vec<_> = state
        .domains
        .ui
        .state
        .exploration
        .current
        .as_ref()
        .unwrap()
        .record
        .proposal
        .as_ref()
        .unwrap()
        .choices
        .iter()
        .map(|choice| choice.media_id)
        .chain(
            state
                .domains
                .ui
                .state
                .exploration
                .journal
                .as_ref()
                .unwrap()
                .additions
                .iter()
                .copied(),
        )
        .collect();
    assert_eq!(membership, parent_members);
    state = stage(
        state,
        &[
            Step::Message(exploration::message(Explore::Cancel)),
            Step::Frames(4),
        ],
        &evidence.join("07-restored-parent-loaded.png"),
        size,
    );
    assert!(
        state.domains.search.state.explanation_id.is_none(),
        "Cancel does not retain the child's disclosure"
    );
    let row = &state.domains.search.state.results[0];
    assert_eq!(
        state.domains.search.state.selection_rationale(row),
        Some(PARENT_REASON)
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .displayed_considered_card(added_ids[2])
            .unwrap()
            .estimated_match_probability,
        Some(0.67)
    );
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        ferrex_player_ui::domains::ui::views::components::view_search_overlay(
            &state,
        )
        .unwrap(),
    );
    let confidence = ui
        .find(iced_test::selector::id(format!(
            "considered-confidence:{}",
            added_ids[2]
        )))
        .unwrap()
        .bounds();
    ui.point_at(iced::Point::new(size.width - 26., size.height * 0.5));
    ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
        delta: iced::mouse::ScrollDelta::Pixels {
            x: 0.,
            y: -(confidence.y - size.height * 0.65).max(0.),
        },
    })]);
    assert!(
        ui.find(iced_test::selector::id(format!(
            "considered-confidence:{}",
            added_ids[2]
        )))
        .unwrap()
        .visible_bounds()
        .is_some()
    );
    let mut steps: Vec<_> = ui.into_messages().map(Step::Message).collect();
    steps.push(Step::Frames(4));
    state = stage(
        state,
        &steps,
        &evidence.join("07-restored-parent-alternatives.png"),
        size,
    );
    assert!(state.domains.ui.state.exploration.preview.is_none());
    assert_eq!(api.discovery_considered_requests().len(), 1);
    assert!(api.discovery_comparison_requests().is_empty());
    state = stage(
        state,
        &[Step::Input("click \"Add visible titles\""), Step::Frames(4)],
        &evidence.join("08-inline-bulk-additions.png"),
        size,
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .additions
            .len(),
        3,
        "bulk add retains the existing manual addition and includes unclassified deterministic matches"
    );
}

/// Exercise the new primary Search route through the real root update/tasks.
#[test]
#[ignore = "requires native WGPU renderer and isolated XDG directories"]
fn native_search_route_detail_back() {
    use ferrex_player_ui::domains::ui::search_sessions::{self, Route};
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let evidence =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&evidence).unwrap();
    let mut state = fixture();
    let results = state.domains.search.state.clone();
    let _ = search_sessions::fresh(&mut state, None);
    let session = state.domains.ui.state.search_sessions.active;
    state.domains.search.state = results;
    state.domains.search.state.presentation = SearchPresentation::Page;
    state.domains.ui.state.view = ViewState::Search(Route::Results(session));
    let depth = (state.domains.ui.state.navigation.depth() as usize - 1);
    let size = Size::new(1280., 900.);
    let media = state.domains.search.state.results[0]
        .media_ref
        .clone()
        .unwrap();
    let query = state.domains.search.state.query.clone();
    let groups = state
        .domains
        .search
        .state
        .results
        .iter()
        .map(|r| r.group_id.clone())
        .collect::<Vec<_>>();
    state = stage(
        state,
        &[
            Step::Message(DomainMessage::Search(SearchMessage::SelectResult(
                media,
            ))),
            Step::Frames(4),
        ],
        &evidence.join("detail.png"),
        size,
    );
    assert!(matches!(
        state.domains.ui.state.view,
        ViewState::MovieDetail { .. }
    ));
    assert_eq!(
        state.domains.search.state.presentation,
        SearchPresentation::Hidden
    );
    state = stage(
        state,
        &[
            Step::Message(DomainMessage::Ui(
                UiShellMessage::NavigateBack.into(),
            )),
            Step::Frames(4),
        ],
        &evidence.join("search-return.png"),
        size,
    );
    assert!(
        matches!(state.domains.ui.state.view, ViewState::Search(Route::Results(id)) if id == session)
    );
    assert_eq!(
        state.domains.search.state.presentation,
        SearchPresentation::Page
    );
    assert_eq!(
        (state.domains.ui.state.navigation.depth() as usize - 1),
        depth
    );
    assert_eq!(state.domains.search.state.query, query);
    assert_eq!(state.domains.search.state.selected_index, Some(0));
    assert_eq!(
        state
            .domains
            .search
            .state
            .results
            .iter()
            .map(|r| r.group_id.clone())
            .collect::<Vec<_>>(),
        groups
    );
}

/// Enter the real Collections directory, then use its distinct primary action.
/// Typing or selecting an idea is local until the user requests a build.
#[test]
#[ignore = "native WGPU with isolated XDG and capture directories"]
fn native_collection_builder_and_lookup_destinations() {
    use super::collection_save_tests::stage_live;
    use ferrex_player_ui::domains::ui::{
        search_sessions::{Focus, Workspace},
        shell_ui::Destination,
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    fs::create_dir_all(&output).unwrap();
    for (label, size, remote) in [
        ("desktop", Size::new(1280., 800.), false),
        ("compact", Size::new(460., 780.), false),
        ("couch", Size::new(1440., 900.), true),
    ] {
        let shot = |step| output.join(format!("{label}-{step}.png"));
        let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
        let mut state = PlayerScenario::DesktopAtmosphereLibrary.build(&config);
        let api = std::sync::Arc::new(
            ferrex_player_ui::infra::testing::TestApiService::new(
                &state.server_url,
            ),
        );
        let snapshot =
            ferrex_player_ui::common::messages::ContentTaskAuthority::capture(
                &state,
            )
            .unwrap()
            .snapshot
            .unwrap();
        api.set_content_access_snapshot(Some(snapshot.snapshot().clone()));
        if label != "compact" {
            api.set_discovery_pipeline_capabilities(builder_capabilities());
        }
        state.api_service = api.clone();
        if remote {
            state.interface_mode =
                ferrex_player_ui::state::InterfaceMode::TenFoot;
        }
        state = stage_live(
            state,
            &[
                Step::Message(DomainMessage::Ui(
                    UiShellMessage::SelectDestination(Destination::Collections)
                        .into(),
                )),
                Step::Frames(8),
            ],
            &shot("collections"),
            size,
        );
        state = stage_live(
            state,
            &[Step::Input("click \"Build a collection\""), Step::Frames(8)],
            &shot(if label == "compact" {
                "unavailable"
            } else {
                "builder"
            }),
            size,
        );
        if label == "compact" {
            assert!(
                !state
                    .domains
                    .ui
                    .state
                    .exploration
                    .pipeline_capabilities
                    .as_ref()
                    .unwrap()
                    .enabled
            );
            api.set_discovery_pipeline_capabilities(builder_capabilities());
            state = stage_live(
                state,
                &[Step::Input("click \"Check again\""), Step::Frames(8)],
                &shot("builder"),
                size,
            );
        }
        assert!(
            state
                .domains
                .ui
                .state
                .exploration
                .pipeline_capabilities
                .as_ref()
                .unwrap()
                .enabled
        );
        let sessions = &state.domains.ui.state.search_sessions;
        assert_eq!(sessions.workspace, Workspace::Builder);
        assert!(state.domains.search.state.query.is_empty());
        assert!(state.domains.ui.state.exploration.pending().is_none());
        if !remote {
            let click = super::collection_save_tests::click_control(
                &state,
                size,
                Focus::Example(0).id(),
            );
            state = stage_live(
                state,
                &[Step::Input(&click), Step::Frames(4)],
                &shot("idea"),
                size,
            );
            assert_eq!(
                state.domains.search.state.query,
                "Quiet mysteries set by the sea"
            );
            assert!(state.domains.search.state.current_strategy.is_none());
            assert!(state.domains.ui.state.exploration.pending().is_none());
        }
        let builder = state.domains.ui.state.search_sessions.active;
        state = stage_live(
            state,
            &[
                Step::Message(DomainMessage::Ui(
                    UiShellMessage::OpenSearchOverlay.into(),
                )),
                Step::Frames(6),
            ],
            &shot("lookup"),
            size,
        );
        assert_eq!(
            state.domains.ui.state.search_sessions.workspace,
            Workspace::Search
        );
        assert_ne!(state.domains.ui.state.search_sessions.active, builder);
        assert!(state.domains.search.state.query.is_empty());
        assert!(state.domains.ui.state.exploration.pending().is_none());
    }
}
