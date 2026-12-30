//! Production candidate controller regressions over disposable in-memory state.
use super::*;
use crate::domains::ui::collections::{
    self, commands::CollectionWorkspaceCommand as C,
};
use ferrex_core::{
    api::types::{collections::*, search::*},
    query::types::MediaTypeFilter,
};
use ferrex_model::{LibraryId, Media, MediaID, MovieID, SeriesID};
use ferrex_player_api::{
    services::api::ApiService,
    testing::{TestApiService, media_fixtures::movie_reference},
};
use std::sync::Arc;

fn card(
    owner: LibraryId,
    series: bool,
    title: &str,
    id: Uuid,
) -> GlobalSearchCard {
    let movie = movie_reference(
        owner,
        ferrex_model::MovieBatchId::new(1).unwrap(),
        100,
    );
    let media = if series {
        let mut details = serde_json::to_value(&movie.details).unwrap();
        details["name"] = title.into();
        Media::Series(Box::new(serde_json::from_value(serde_json::json!({
            "id":id,"library_id":owner,"tmdb_id":100,"title":title,"details":details,"endpoint":"/series/fixture"
        })).unwrap()))
    } else {
        let mut movie = movie;
        movie.id = MovieID(id);
        Media::Movie(Box::new(movie))
    };
    let media_id = if series {
        MediaID::Series(SeriesID(id))
    } else {
        MediaID::Movie(MovieID(id))
    };
    GlobalSearchCard {
        id: format!("{media_id:?}"),
        media_id,
        library_id: owner,
        title: title.into(),
        subtitle: None,
        year: None,
        poster_iid: None,
        poster_path: None,
        media,
    }
}
async fn fixture(
    scope: CollectionMediaScope,
) -> (State, CollectionId, Arc<TestApiService>) {
    let (mut state, id, _) = collections::hydration::tests::fixture(2).await;
    let original = collections::collections_tab(&state).unwrap().workspaces
        [&id]
        .published()
        .unwrap()
        .clone();
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let user = api.fetch_current_user().await.unwrap();
    state.domains.auth.state.auth_flow =
        ferrex_player_auth::AuthenticationFlow::Authenticated {
            user: user.clone(),
            mode: ferrex_player_auth::types::AuthenticationMode::Online,
        };
    crate::connection::testing::bind(&mut state);
    // The account change sent Navigation Home (D6); this account's page is
    // the collection.
    state.domains.ui.state.view =
        crate::domains::ui::types::ViewState::CollectionDetail {
            collection_id: id,
        };
    state.domains.auth.state.user_permissions =
        Some(api.fetch_my_permissions().await.unwrap());
    ferrex_player_api::testing::stubs::api::edit_receipt(
        state.content_access.as_mut().unwrap(),
        |a| a.account_id = user.id,
    );
    state.api_service = api.clone();
    collections::sync_collection_account(&mut state);
    let mut original = original;
    original.detail.summary.media_scope = scope;
    original.detail.summary.owner.user_id = Some(user.id);
    let mut w = collections::state::CollectionWorkspace::default();
    w.observe(original.clone()).unwrap();
    w.begin_edit().unwrap();
    let tab = collections::collections_tab_mut(&mut state);
    tab.summaries.push(original.detail.summary);
    tab.workspaces.insert(id, w);
    (state, id, api)
}
async fn complete(state: &mut State, task: Task<DomainMessage>) {
    use futures::StreamExt;
    let mut stream =
        iced_runtime::task::into_stream(task).expect("candidate read");
    while let Some(action) = stream.next().await {
        if let iced_runtime::Action::Output(DomainMessage::Ui(
            crate::domains::ui::messages::UiMessage::Collections(message),
        )) = action
        {
            drop(collections::update_collections_ui(state, message));
        }
    }
}

#[tokio::test]
async fn server_series_token_match_survives_projection_and_stages_exact_identity()
 {
    let (mut state, id, api) = fixture(CollectionMediaScope::Types {
        media_types: vec![CollectionMediaKind::Series],
    })
    .await;
    let owner = state.content_access.as_ref().unwrap().permitted_library_ids[0];
    let series = card(owner, true, "The Good Place", Uuid::from_u128(88));
    api.set_global_search_response(GlobalSearchResponse {
        groups: vec![GlobalSearchGroup {
            id: series.id.clone(),
            card: series.clone(),
            primary_match: Some(GlobalSearchMatch {
                tier: GlobalSearchMatchTier::FullToken,
                field: ferrex_core::query::types::SearchField::Title,
                label: "All title words".into(),
            }),
            episodes: vec![],
            total_matching_episodes: 0,
        }],
        total_groups: 1,
        next_cursor: None,
        policy_revision: 1,
        group_type: None,
    });
    state.domains.ui.state.scope = crate::domains::ui::shell_ui::Scope::Library(
        LibraryId(Uuid::from_u128(987)),
    );
    let original = collections_tab(&state).unwrap().workspaces[&id]
        .published()
        .unwrap()
        .clone();
    let _ = update(&mut state, id, CandidateAction::Open);
    let _ = collections::update_collections_ui(
        &mut state,
        M::Workspace {
            collection_id: id,
            command: C::Query("good place the".into()),
        },
    );
    let task = search(&mut state, id);
    complete(&mut state, task).await;
    let request = api.global_search_requests().pop().unwrap();
    assert_eq!(request.filters.media_type, Some(MediaTypeFilter::Series));
    assert!(
        request.filters.library_ids.is_empty(),
        "visible Browse library never limits collection scope"
    );
    let w = collections_tab_mut(&mut state)
        .workspaces
        .get_mut(&id)
        .unwrap();
    let rows = w.library_input().unwrap().rows;
    assert_eq!(
        rows.len(),
        1,
        "server token match is not a literal substring"
    );
    assert_eq!(rows[0].media_id, series.media_id);
    let key = rows[0].item_key.clone();
    w.select(key, true).unwrap();
    let _ = update(&mut state, id, CandidateAction::StageSelected);
    let w = &collections_tab(&state).unwrap().workspaces[&id];
    assert!(w.error.is_none(), "{:?}", w.error);
    assert_eq!(
        w.published(),
        Some(&original),
        "stage never writes published membership"
    );
    let draft = w.draft.as_ref().unwrap();
    assert_eq!(
        &draft.members[..original.members.len()],
        original.members.as_slice()
    );
    assert_eq!(draft.members.last().unwrap().media_id, series.media_id);
    assert!(
        matches!(draft.edits.as_slice(), [ferrex_player_api::collection_authoring::CollectionEdit::Add { media_id, .. }] if *media_id == series.media_id)
    );
    // Install the disposable complete authoring observation, then exercise the
    // same Save request builder used by the production authoring reducer.
    let grant = state.content_access.as_ref().unwrap();
    let authority =
        ferrex_player_api::collection_authoring::CollectionAuthoringAuthority {
            server_id: grant.server_id,
            policy_revision: grant.policy_revision,
            corpus_revision: grant.corpus_revision,
        };
    let revision = original.detail.summary.version.revision;
    let w = collections_tab_mut(&mut state)
        .workspaces
        .get_mut(&id)
        .unwrap();
    let draft = w.draft.as_mut().unwrap();
    draft.authoring = Some(ferrex_player_api::collection_authoring::CollectionAuthoringState {
        schema_version: 1,
        collection_id: id,
        definition_revision: revision,
        title: original.detail.summary.title.clone(),
        duplicate_policy: original.detail.summary.duplicate_policy,
        definition: ferrex_player_api::collection_authoring::CollectionAuthoringDefinition::Manual,
        authority: authority.clone(),
    });
    draft.observation = Some(
        ferrex_player_api::collection_authoring::CollectionEditObservation {
            definition_revision: revision,
            authority,
            live_version: None,
            ordered_membership_hash: "disposable-complete-source".into(),
            member_count: original.members.len(),
        },
    );
    let request = w.edit_request(Uuid::new_v4()).unwrap();
    let payload = serde_json::to_value(&request).unwrap();
    assert_eq!(payload["edits"].as_array().unwrap().len(), 1);
    assert_eq!(
        payload["edits"][0]["media_id"],
        serde_json::to_value(series.media_id).unwrap()
    );
    assert!(
        w.media_hydration.flight.is_none(),
        "selection/add never requests rich metadata"
    );
    let _ = update(&mut state, id, CandidateAction::Back);
    let w = &collections_tab(&state).unwrap().workspaces[&id];
    assert!(w.candidates.is_none());
    assert_eq!(
        w.library_input().unwrap().rows.len(),
        original.members.len() + 1
    );
}

#[tokio::test]
async fn mixed_scope_keeps_same_uuid_movie_and_series_and_rejects_wrong_scope_owner_and_stale_reply()
 {
    let (mut state, id, _) = fixture(CollectionMediaScope::All).await;
    let owner = state.content_access.as_ref().unwrap().permitted_library_ids[0];
    let movie = card(owner, false, "Same title", Uuid::from_u128(77));
    let series = card(owner, true, "Same title", Uuid::from_u128(77));
    let project = |c: &GlobalSearchCard| {
        collections::collection_picker_item_from_search(
            ferrex_player_search::SearchResponse {
                media_ref: Some(c.media.clone()),
                title: c.title.clone(),
                subtitle: None,
                year: None,
                poster_url: None,
                match_label: String::new(),
                search_match: None,
                group_id: c.id.clone(),
                is_episode_match: false,
                discovery_facts: vec![],
                discovery_interpretation: None,
                discovery_selection_rationale: None,
                match_field: ferrex_core::query::types::SearchField::Title,
                library_id: Some(c.library_id),
            },
        )
        .unwrap()
    };
    let _ = update(&mut state, id, CandidateAction::Open);
    let generation = collections_tab(&state).unwrap().workspaces[&id]
        .candidates
        .as_ref()
        .unwrap()
        .generation;
    let mut denied = project(&series);
    denied.library_id = Some(LibraryId(Uuid::from_u128(999)));
    let _ = loaded(
        &mut state,
        id,
        generation,
        String::new(),
        Ok(vec![project(&movie), project(&series), denied]),
    );
    let w = collections_tab_mut(&mut state)
        .workspaces
        .get_mut(&id)
        .unwrap();
    assert_eq!(w.library_input().unwrap().rows.len(), 2);
    w.update(C::Order(
        collections::model::CollectionViewOrder::TitleDescending,
    ))
    .unwrap();
    w.select_visible();
    let _ = update(&mut state, id, CandidateAction::StageSelected);
    let w = &collections_tab(&state).unwrap().workspaces[&id];
    assert!(w.error.is_none());
    assert_eq!(w.draft.as_ref().unwrap().edits.len(), 2);
    let _ = collections::update_collections_ui(
        &mut state,
        M::Workspace {
            collection_id: id,
            command: C::Query("another".into()),
        },
    );
    let _ = loaded(
        &mut state,
        id,
        generation,
        String::new(),
        Ok(vec![project(&movie)]),
    );
    assert_eq!(
        collections_tab(&state).unwrap().workspaces[&id]
            .library_input()
            .unwrap()
            .rows
            .len(),
        0
    );
    let _ = update(&mut state, id, CandidateAction::Back);
    let w = collections_tab_mut(&mut state)
        .workspaces
        .get_mut(&id)
        .unwrap();
    w.undo_last_change().unwrap();
    assert!(
        w.draft.as_ref().unwrap().edits.is_empty(),
        "one batch action undoes atomically"
    );
    let _ = update(&mut state, id, CandidateAction::Open);
    let generation = collections_tab(&state).unwrap().workspaces[&id]
        .candidates
        .as_ref()
        .unwrap()
        .generation;
    ferrex_player_api::testing::stubs::api::edit_receipt(
        state.content_access.as_mut().unwrap(),
        |a| a.policy_revision += 1,
    );
    // A changed policy is a new session of the lifecycle (D6).
    crate::connection::testing::bind(&mut state);
    let _ = loaded(
        &mut state,
        id,
        generation,
        String::new(),
        Ok(vec![project(&series)]),
    );
    assert!(
        collections_tab(&state).unwrap().workspaces[&id]
            .candidates
            .as_ref()
            .unwrap()
            .rows
            .is_empty()
    );
}

fn seed_http_fixture(
    grant: ferrex_core::domain::content_access::ContentAccessSnapshot,
) -> (
    String,
    std::thread::JoinHandle<Vec<(String, serde_json::Value)>>,
) {
    seed_http_fixture_scoped(grant, None, None)
}
fn seed_http_fixture_scoped(
    grant: ferrex_core::domain::content_access::ContentAccessSnapshot,
    expected_type: Option<MediaTypeFilter>,
    expected_library: Option<LibraryId>,
) -> (
    String,
    std::thread::JoinHandle<Vec<(String, serde_json::Value)>>,
) {
    use ferrex_core::api::types::{
        catalog_indices::*, collection_authoring::BrowseCollectionObservation,
        media_cards::*,
    };
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let worker = std::thread::spawn(move || {
        let movie_count: usize =
            if matches!(expected_type, Some(MediaTypeFilter::Series)) {
                0
            } else {
                60
            };
        let series_count: usize =
            if matches!(expected_type, Some(MediaTypeFilter::Movie)) {
                0
            } else {
                2
            };
        let mut journal = Vec::new();
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_secs(10);
        let stamp = AllLibraryIndexStamp {
            account_id: grant.account_id,
            server_id: grant.server_id,
            policy_revision: grant.policy_revision,
            corpus_revision: grant.corpus_revision,
            catalog_sequence: 3,
            watch_sequence: 4,
        };
        // One capabilities negotiation per login (the desktop client memoizes it),
        // then the index read and the card summary resolve.
        for _ in 0..3 {
            let (mut socket, _) = loop {
                match listener.accept() {
                    Ok(socket) => break socket,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "missing request: {journal:?}"
                        );
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0; 8192];
            let (path, body) = loop {
                let size = socket.read(&mut buffer).unwrap();
                assert!(size > 0);
                bytes.extend_from_slice(&buffer[..size]);
                if let Some(header) =
                    bytes.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    let text = String::from_utf8_lossy(&bytes[..header]);
                    let length = text
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|s| s.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if bytes.len() >= header + 4 + length {
                        let path =
                            text.split_whitespace().nth(1).unwrap().to_owned();
                        break (
                            path,
                            if length == 0 {
                                serde_json::Value::Null
                            } else {
                                serde_json::from_slice(
                                    &bytes[header + 4..header + 4 + length],
                                )
                                .unwrap()
                            },
                        );
                    }
                }
            };
            let data = if body.is_null() {
                serde_json::json!({"schema_version":1,"all_libraries_v1":true,"card_summaries_v1":true,"library_scoped_indices_v1":true,"supported_sorts":["title"],"supported_filter_modes":[],"max_members":1000})
            } else if path.ends_with("cards:resolve") {
                let request: ResolveMediaCardsRequest =
                    serde_json::from_value(body.clone()).unwrap();
                assert_eq!(request.expected, Some(stamp.clone()));
                assert_eq!(
                    request.media_ids.len(),
                    (movie_count + series_count).min(50)
                );
                if matches!(expected_type, Some(MediaTypeFilter::Series)) {
                    assert!(
                        request
                            .media_ids
                            .iter()
                            .all(|id| matches!(id, MediaID::Series(_)))
                    );
                }
                let items = request
                    .media_ids
                    .iter()
                    .map(|id| ResolvedMediaCard {
                        media_id: *id,
                        library_id: Some(grant.permitted_library_ids[0]),
                        summary: Some(MediaCardSummary {
                            facts: Default::default(),
                            title: match id {
                                MediaID::Series(id)
                                    if id.0 == Uuid::from_u128(700) =>
                                {
                                    "The Good Place".into()
                                }
                                MediaID::Series(_) => "Archer".into(),
                                _ => format!("Movie {id:?}"),
                            },
                            year: None,
                            synopsis: None,
                            poster_iid: None,
                            backdrop_iid: None,
                            theme_color: None,
                            available_seasons: None,
                            number_of_seasons: None,
                        }),
                    })
                    .collect();
                serde_json::to_value(ResolveMediaCardsResponse {
                    schema_version: 1,
                    request_id: request.request_id,
                    stamp: stamp.clone(),
                    items,
                })
                .unwrap()
            } else {
                let request: AllLibraryIndicesRequest =
                    serde_json::from_value(body.clone()).unwrap();
                assert_eq!(request.filters.media_type, expected_type);
                assert_eq!(request.library_id, expected_library);
                let libraries = expected_library.map_or_else(
                    || grant.permitted_library_ids.clone(),
                    |library| vec![library],
                );
                let query = crate::domains::ui::library_ui::all_libraries::expected_query(&request.filters, &libraries);
                let mut items: Vec<_> = (0..movie_count)
                    .map(|i| CatalogIndexEntry {
                        media_id: MediaID::Movie(MovieID(Uuid::from_u128(
                            1000 + i as u128,
                        ))),
                        library_id: grant.permitted_library_ids[0],
                    })
                    .collect();
                items.extend([700, 701].into_iter().take(series_count).map(
                    |id| CatalogIndexEntry {
                        media_id: MediaID::Series(SeriesID(Uuid::from_u128(
                            id,
                        ))),
                        library_id: grant.permitted_library_ids[0],
                    },
                ));
                let ids: Vec<_> = items.iter().map(|i| i.media_id).collect();
                let observation = BrowseCollectionObservation { authority:ferrex_core::api::types::collection_authoring::CollectionAuthoringAuthority { server_id:grant.server_id, policy_revision:grant.policy_revision, corpus_revision:grant.corpus_revision }, query_hash:ferrex_core::application::lab_selection::canonical_hash(&query).unwrap(), ordered_membership_hash:ferrex_core::application::lab_selection::canonical_hash(&ids).unwrap(), member_count:items.len() };
                serde_json::to_value(AllLibraryIndicesResponse {
                    sort_groups: vec![],
                    sort_values: vec![],
                    schema_version: 1,
                    request_id: request.request_id,
                    stamp: stamp.clone(),
                    items,
                    movies: (0..movie_count as u32).collect(),
                    series: (movie_count as u32
                        ..(movie_count + series_count) as u32)
                        .collect(),
                    counts: CatalogPartitionCounts {
                        movies: CatalogPartitionCount {
                            total: 60,
                            matched: movie_count as _,
                        },
                        series: CatalogPartitionCount {
                            total: 2,
                            matched: series_count as _,
                        },
                    },
                    complete: true,
                    normalized_query: Some(query),
                    observation: Some(observation),
                })
                .unwrap()
            };
            journal.push((path, body));
            let envelope = serde_json::to_vec(
                &ferrex_core::api::types::ApiResponse::success(data),
            )
            .unwrap();
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",envelope.len()).unwrap();
            socket.write_all(&envelope).unwrap();
        }
        journal
    });
    (url, worker)
}

#[tokio::test]
async fn cold_mixed_seed_uses_bounded_canonical_summaries_and_returns_to_exact_collection_origin()
 {
    let (mut state, id, _) = fixture(CollectionMediaScope::All).await;
    let original = collections_tab(&state).unwrap().workspaces[&id].clone();
    let (url, server) = seed_http_fixture(
        state.content_access.clone().unwrap().snapshot().clone(),
    );
    let client = Arc::new(ferrex_player_api::ApiClient::new(url.clone()));
    client
        .set_token(Some(ferrex_core::player_prelude::AuthToken {
            access_token: "seed-fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: None,
            scope: Default::default(),
        }))
        .await;
    state.server_url = url;
    state.api_service = Arc::new(
        ferrex_player_api::adapters::api_client_adapter::ApiClientAdapter::new(
            client,
        ),
    );
    collections::sync_collection_account(&mut state);
    let tab = collections_tab_mut(&mut state);
    tab.summaries
        .push(original.published().unwrap().detail.summary.clone());
    tab.workspaces.insert(id, original.clone());
    let surface = library_surface::retained_mut(&mut state)
        .surface_mut(SurfaceId::Collection(id));
    surface.scroll_y = 321.;
    surface.anchor = Some(library_surface::ItemKey("original-anchor".into()));
    surface.focused = Some(library_surface::ItemKey("original-focus".into()));
    let task = update(&mut state, id, CandidateAction::Open).task;
    complete(&mut state, task).await;
    let w = collections_tab_mut(&mut state)
        .workspaces
        .get_mut(&id)
        .unwrap();
    assert_eq!(w.library_input().unwrap().rows.len(), 50);
    let series = w
        .library_input()
        .unwrap()
        .rows
        .iter()
        .find(|m| m.title == "The Good Place")
        .unwrap()
        .clone();
    assert_eq!(
        series.media_id,
        MediaID::Series(SeriesID(Uuid::from_u128(700)))
    );
    assert_eq!(
        w.library_input()
            .unwrap()
            .rows
            .iter()
            .filter(|m| matches!(m.media_id, MediaID::Series(_)))
            .count(),
        2,
        "Movies prefix cannot hide Series"
    );
    w.select(series.item_key, true).unwrap();
    let _ = update(&mut state, id, CandidateAction::StageSelected);
    let w = &collections_tab(&state).unwrap().workspaces[&id];
    assert!(w.error.is_none());
    assert_eq!(w.published(), original.published());
    assert_eq!(
        w.draft.as_ref().unwrap().members.last().unwrap().media_id,
        series.media_id
    );
    assert!(w.media_hydration.flight.is_none());
    let _ = update(&mut state, id, CandidateAction::Back);
    let surface =
        &library_surface::retained(&state).surfaces[&SurfaceId::Collection(id)];
    assert_eq!(surface.scroll_y, 321.);
    assert_eq!(surface.anchor.as_ref().unwrap().0, "original-anchor");
    assert_eq!(surface.focused.as_ref().unwrap().0, "original-focus");
    assert!(
        state
            .domains
            .ui
            .state
            .repo_accessor
            .qualified_media(
                state.content_access.as_ref().unwrap(),
                None,
                &[ferrex_player_repository::QualifiedMediaQuery {
                    media_id: series.media_id,
                    expected_library: None
                }]
            )
            .unwrap()
            .records[0]
            .is_none(),
        "seed never installs full media"
    );
    let journal = server.join().unwrap();
    assert!(
        journal
            .iter()
            .all(|(path, _)| !path.contains("references:resolve"))
    );
    assert_eq!(journal.len(), 3);
    assert!(
        journal[0].0.ends_with("/indices/capabilities")
            && journal[1].0.ends_with("/indices/all")
            && journal[2].0.ends_with("cards:resolve"),
        "{:?}",
        journal
            .iter()
            .map(|(path, _)| path.as_str())
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn scoped_search_filters_movies_series_and_library_without_widening_membership()
 {
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let service = Arc::new(ferrex_player_search::SearchService::new(
        Some(api.clone()),
        None,
    ));
    for (scope, kind, libraries) in [
        (
            CollectionMediaScope::Types {
                media_types: vec![CollectionMediaKind::Movie],
            },
            Some(MediaTypeFilter::Movie),
            vec![],
        ),
        (
            CollectionMediaScope::Types {
                media_types: vec![CollectionMediaKind::Series],
            },
            Some(MediaTypeFilter::Series),
            vec![],
        ),
        (CollectionMediaScope::All, None, vec![]),
        (
            CollectionMediaScope::Library {
                library_id: LibraryId(Uuid::from_u128(11)),
                media_types: vec![CollectionMediaKind::Series],
            },
            Some(MediaTypeFilter::Series),
            vec![Uuid::from_u128(11)],
        ),
    ] {
        collections::search_collection_picker_scoped(
            service.clone(),
            "title".into(),
            scope,
        )
        .await
        .unwrap();
        let request = api.global_search_requests().pop().unwrap();
        assert_eq!(request.filters.media_type, kind);
        assert_eq!(request.filters.library_ids, libraries);
        assert_eq!(request.page_size, 50);
    }
    let (mut state, id, _) = fixture(CollectionMediaScope::Types {
        media_types: vec![CollectionMediaKind::Movie],
    })
    .await;
    let owner = state.content_access.as_ref().unwrap().permitted_library_ids[0];
    let series = CollectionPickerItem {
        media_id: MediaID::Series(SeriesID(Uuid::from_u128(71))),
        media_kind: CollectionMediaKind::Series,
        title: "The Good Place".into(),
        subtitle: None,
        library_id: Some(owner),
    };
    assert!(
        permitted(&state, id, vec![series]).is_empty(),
        "Series cannot widen a Movie-only collection"
    );
    let _ = update(&mut state, id, CandidateAction::Open);
    let generation = collections_tab(&state).unwrap().workspaces[&id]
        .candidates
        .as_ref()
        .unwrap()
        .generation;
    collections::member_media_route_left(&mut state);
    let item = CollectionPickerItem {
        media_id: MediaID::Movie(MovieID(Uuid::from_u128(73))),
        media_kind: CollectionMediaKind::Movie,
        title: "Movie".into(),
        subtitle: None,
        library_id: Some(owner),
    };
    let _ = loaded(&mut state, id, generation, String::new(), Ok(vec![item]));
    assert!(
        collections_tab(&state).unwrap().workspaces[&id]
            .candidates
            .as_ref()
            .unwrap()
            .rows
            .is_empty(),
        "prior visit cannot publish candidates"
    );
}

#[tokio::test]
async fn native_logout_after_seed_read_before_completion_cannot_publish_candidates()
 {
    use futures::StreamExt;
    let (mut state, id, _) = fixture(CollectionMediaScope::All).await;
    let original = collections_tab(&state).unwrap().workspaces[&id].clone();
    let (url, server) = seed_http_fixture(
        state.content_access.clone().unwrap().snapshot().clone(),
    );
    let client = Arc::new(ferrex_player_api::ApiClient::new(url.clone()));
    client
        .set_token(Some(ferrex_core::player_prelude::AuthToken {
            access_token: "seed-race-fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: None,
            scope: Default::default(),
        }))
        .await;
    state.server_url = url;
    state.api_service = Arc::new(
        ferrex_player_api::adapters::api_client_adapter::ApiClientAdapter::new(
            client.clone(),
        ),
    );
    collections::sync_collection_account(&mut state);
    let tab = collections_tab_mut(&mut state);
    tab.summaries
        .push(original.published().unwrap().detail.summary.clone());
    tab.workspaces.insert(id, original);
    let task = update(&mut state, id, CandidateAction::Open).task;
    let mut stream = iced_runtime::task::into_stream(task).unwrap();
    let mut completions = Vec::new();
    while let Some(action) = stream.next().await {
        if let iced_runtime::Action::Output(DomainMessage::Ui(
            crate::domains::ui::messages::UiMessage::Collections(message),
        )) = action
        {
            completions.push(message);
        }
    }
    // Capabilities are negotiated once per login, then the index read and the resolve.
    assert_eq!(server.join().unwrap().len(), 3);
    assert_eq!(completions.len(), 1);
    client.set_token(None).await;
    for message in completions {
        drop(collections::update_collections_ui(&mut state, message));
    }
    let c = collections_tab(&state).unwrap().workspaces[&id]
        .candidates
        .as_ref()
        .unwrap();
    assert!(
        c.rows.is_empty(),
        "a completed old-login read cannot publish"
    );
    assert!(c.items.is_empty());
    assert!(c.error.is_some());
}

#[tokio::test]
async fn live_series_candidate_stages_canonical_pin_without_changing_saved_scope_or_membership()
 {
    use ferrex_core::api::types::live_collections::LiveCollectionPolicyState;
    use ferrex_model::{EpisodeID, SeasonID};
    use ferrex_player_api::collection_authoring::*;
    for scope in [
        CollectionMediaScope::All,
        CollectionMediaScope::Types {
            media_types: vec![CollectionMediaKind::Series],
        },
    ] {
        let (mut state, id, _) = fixture(scope.clone()).await;
        let original = collections_tab(&state).unwrap().workspaces[&id]
            .published()
            .unwrap()
            .clone();
        let grant = state.content_access.as_ref().unwrap().clone();
        let owner = grant.permitted_library_ids[0];
        let revision = original.detail.summary.version.revision;
        let authority = CollectionAuthoringAuthority {
            server_id: grant.server_id,
            policy_revision: grant.policy_revision,
            corpus_revision: grant.corpus_revision,
        };
        let version =
            ferrex_core::api::types::live_collections::LiveCollectionVersion {
                policy: 2,
                membership: 3,
                overlay: 4,
            };
        let w = collections_tab_mut(&mut state)
            .workspaces
            .get_mut(&id)
            .unwrap();
        let draft = w.draft.as_mut().unwrap();
        // The actual configured authoring definition is authoritative even when
        // the read summary labels this saved Discovery collection Manual.
        assert_eq!(draft.definition.summary.kind, CollectionKind::Manual);
        draft.authoring = Some(CollectionAuthoringState { schema_version:1, collection_id:id, definition_revision:revision, title:original.detail.summary.title.clone(), duplicate_policy:original.detail.summary.duplicate_policy,
            definition:CollectionAuthoringDefinition::Live { version, policy:LiveCollectionPolicyState::Configured { policy:serde_json::from_value(serde_json::json!({"discovery":{"request_id":Uuid::from_u128(99),"pipeline":ferrex_core::api::types::semantic_discovery::DiscoveryPipelineOptions::default(),"prompt":"fixture","language":null},"refresh_interval_minutes":60,"automatic":false})).unwrap() }, pinned:vec![],excluded:vec![],order:vec![] }, authority:authority.clone() });
        draft.observation = Some(CollectionEditObservation {
            definition_revision: revision,
            authority,
            live_version: Some(version),
            ordered_membership_hash: "disposable-complete-live-source".into(),
            member_count: original.members.len(),
        });
        assert!(draft.is_live());
        w.edit_source = Some(CollectionEditableSnapshot {
            schema_version: 1,
            state: draft.authoring.clone().unwrap(),
            observation: draft.observation.clone().unwrap(),
            items: original
                .members
                .iter()
                .map(|member| CollectionEditableMember {
                    item_key: member.item_key.clone(),
                    position: member.position,
                    media_id: Some(member.media_id),
                    title: Some(member.title.clone()),
                    availability: CollectionEditableAvailability::Available,
                })
                .collect(),
            complete: true,
        });
        w.source_changed();
        let _ = update(&mut state, id, CandidateAction::Open);
        let generation = collections_tab(&state).unwrap().workspaces[&id]
            .candidates
            .as_ref()
            .unwrap()
            .generation;
        let series_id = MediaID::Series(SeriesID(Uuid::from_u128(88)));
        let item = |media_id| CollectionPickerItem {
            media_id,
            media_kind: (&media_id).into(),
            library_id: Some(owner),
            title: "The Good Place".into(),
            subtitle: None,
        };
        let series = item(series_id);
        let episode = item(MediaID::Episode(EpisodeID(Uuid::from_u128(89))));
        let season = item(MediaID::Season(SeasonID(Uuid::from_u128(90))));
        let _ = loaded(
            &mut state,
            id,
            generation,
            String::new(),
            Ok(vec![series, episode.clone(), season.clone()]),
        );
        let w = collections_tab_mut(&mut state)
            .workspaces
            .get_mut(&id)
            .unwrap();
        let rows = w.library_input().unwrap().rows;
        assert_eq!(
            rows.len(),
            1,
            "Live admits Series and refuses Episode/Season"
        );
        w.select(rows[0].item_key.clone(), true).unwrap();
        let _ = update(&mut state, id, CandidateAction::StageSelected);
        let w = collections_tab_mut(&mut state)
            .workspaces
            .get_mut(&id)
            .unwrap();
        assert!(w.error.is_none(), "{:?}", w.error);
        assert_eq!(w.published(), Some(&original));
        assert_eq!(
            w.draft.as_ref().unwrap().definition.summary.media_scope,
            scope
        );
        assert_eq!(
            w.draft.as_ref().unwrap().members,
            original.members,
            "no predicted Live membership"
        );
        let request = w.edit_request(Uuid::new_v4()).unwrap();
        assert!(
            matches!(request.expected, CollectionEditVersion::Live { version:v,.. } if v==version)
        );
        assert!(
            matches!(request.edits.as_slice(),[CollectionEdit::Add { media_id,title_override:None,.. }] if *media_id==series_id)
        );
        for rejected in [episode, season] {
            let member =
                CollectionMember::new(rejected.media_id, rejected.title, 0);
            assert!(
                w.stage_add(member).is_err(),
                "direct staging cannot bypass Live media kinds"
            );
        }
        assert_eq!(w.draft.as_ref().unwrap().edits.len(), 1);
        let _ = update(&mut state, id, CandidateAction::Back);
        let w = collections_tab_mut(&mut state)
            .workspaces
            .get_mut(&id)
            .unwrap();
        w.undo_last_change().unwrap();
        assert!(w.draft.as_ref().unwrap().edits.is_empty());
        assert_eq!(w.published(), Some(&original));
    }
}

#[tokio::test]
async fn candidate_media_type_search_keeps_valid_selection_query_order_and_staged_series()
 {
    let (mut state, id, api) = fixture(CollectionMediaScope::All).await;
    let original = collections_tab(&state).unwrap().workspaces[&id]
        .published()
        .unwrap()
        .clone();
    let owner = state.content_access.as_ref().unwrap().permitted_library_ids[0];
    let movie = card(owner, false, "A movie", Uuid::from_u128(500));
    let series = card(owner, true, "The Good Place", Uuid::from_u128(501));
    api.set_global_search_response(GlobalSearchResponse {
        groups: [movie.clone(), series.clone()]
            .into_iter()
            .map(|card| GlobalSearchGroup {
                id: card.id.clone(),
                card,
                primary_match: Some(GlobalSearchMatch {
                    tier: GlobalSearchMatchTier::FullToken,
                    field: ferrex_core::query::types::SearchField::Title,
                    label: "Fixture token match".into(),
                }),
                episodes: vec![],
                total_matching_episodes: 0,
            })
            .collect(),
        total_groups: 2,
        next_cursor: None,
        policy_revision: 1,
        group_type: None,
    });
    let _ = update(&mut state, id, CandidateAction::Open);
    let task = collections::update_collections_ui(
        &mut state,
        M::Workspace {
            collection_id: id,
            command: C::Query("good place the".into()),
        },
    )
    .task;
    complete(&mut state, task).await;
    let w = collections_tab_mut(&mut state)
        .workspaces
        .get_mut(&id)
        .unwrap();
    let movie_key = w
        .candidates
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .find(|row| row.media_id == movie.media_id)
        .unwrap()
        .item_key
        .clone();
    let series_key = w
        .candidates
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .find(|row| row.media_id == series.media_id)
        .unwrap()
        .item_key
        .clone();
    w.select(movie_key.clone(), true).unwrap();
    let _ = update(&mut state, id, CandidateAction::StageSelected);
    let w = collections_tab_mut(&mut state)
        .workspaces
        .get_mut(&id)
        .unwrap();
    w.select(series_key.clone(), true).unwrap();
    w.update(C::Order(
        collections::model::CollectionViewOrder::TitleDescending,
    ))
    .unwrap();
    let old_generation = w.candidates.as_ref().unwrap().generation;
    let task = collections::update_collections_ui(
        &mut state,
        M::Workspace {
            collection_id: id,
            command: C::CandidateMediaType(CandidateMediaType::Series),
        },
    )
    .task;
    complete(&mut state, task).await;
    let request = api.global_search_requests().pop().unwrap();
    assert_eq!(request.filters.media_type, Some(MediaTypeFilter::Series));
    assert!(request.filters.library_ids.is_empty());
    let w = collections_tab(&state)
        .unwrap()
        .workspaces
        .get(&id)
        .unwrap();
    let c = w.candidates.as_ref().unwrap();
    assert_eq!(c.query, "good place the");
    assert_eq!(
        c.order,
        collections::model::CollectionViewOrder::TitleDescending
    );
    assert_eq!(
        c.rows.len(),
        1,
        "server reply cannot widen the selected type"
    );
    assert!(
        c.selected.contains(&series_key),
        "still-admitted selection survives the type read"
    );
    assert!(!c.selected.contains(&movie_key));
    assert_eq!(
        w.draft.as_ref().unwrap().edits.len(),
        1,
        "already staged Movie remains staged"
    );
    let _ = loaded(
        &mut state,
        id,
        old_generation,
        "good place the".into(),
        Ok(vec![]),
    );
    assert_eq!(
        collections_tab(&state).unwrap().workspaces[&id]
            .candidates
            .as_ref()
            .unwrap()
            .rows
            .len(),
        1,
        "pre-change reply cannot publish"
    );
    let _ = update(&mut state, id, CandidateAction::StageSelected);
    let w = collections_tab(&state)
        .unwrap()
        .workspaces
        .get(&id)
        .unwrap();
    let ids: Vec<_> = w
        .draft
        .as_ref()
        .unwrap()
        .edits
        .iter()
        .filter_map(|edit| match edit {
            ferrex_player_api::collection_authoring::CollectionEdit::Add {
                media_id,
                ..
            } => Some(*media_id),
            _ => None,
        })
        .collect();
    assert_eq!(ids, vec![movie.media_id, series.media_id]);
    assert_eq!(w.published(), Some(&original));
    assert_eq!(
        w.draft.as_ref().unwrap().definition.summary.media_scope,
        CollectionMediaScope::All
    );
    let task = collections::update_collections_ui(
        &mut state,
        M::Workspace {
            collection_id: id,
            command: C::CandidateMediaType(CandidateMediaType::AllAllowed),
        },
    )
    .task;
    complete(&mut state, task).await;
    assert_eq!(
        api.global_search_requests()
            .pop()
            .unwrap()
            .filters
            .media_type,
        None
    );
    let w = collections_tab(&state)
        .unwrap()
        .workspaces
        .get(&id)
        .unwrap();
    assert!(
        w.candidates
            .as_ref()
            .unwrap()
            .selected
            .contains(&series_key)
    );
    assert_eq!(w.draft.as_ref().unwrap().edits.len(), 2);

    let (mut restricted, id, api) = fixture(CollectionMediaScope::Types {
        media_types: vec![CollectionMediaKind::Series],
    })
    .await;
    let _ = update(&mut restricted, id, CandidateAction::Open);
    let _ = collections::update_collections_ui(
        &mut restricted,
        M::Workspace {
            collection_id: id,
            command: C::CandidateMediaType(CandidateMediaType::Movies),
        },
    );
    let w = &collections_tab(&restricted).unwrap().workspaces[&id];
    assert!(w.error.is_some());
    assert_eq!(
        w.candidates.as_ref().unwrap().media_type,
        CandidateMediaType::AllAllowed
    );
    assert!(
        api.global_search_requests().is_empty(),
        "invalid choice dispatches no search"
    );
    collections::search_collection_picker_filtered(
        Arc::new(ferrex_player_search::SearchService::new(
            Some(api.clone()),
            None,
        )),
        "title".into(),
        w.draft
            .as_ref()
            .unwrap()
            .definition
            .summary
            .media_scope
            .clone(),
        CandidateMediaType::AllAllowed,
    )
    .await
    .unwrap();
    assert_eq!(
        api.global_search_requests()
            .pop()
            .unwrap()
            .filters
            .media_type,
        Some(MediaTypeFilter::Series),
        "All allowed keeps the saved Series-only restriction"
    );
}

#[tokio::test]
async fn candidate_media_type_cold_seed_filters_series_before_summary_bound_and_keeps_library()
 {
    let (mut state, id, _) = fixture(CollectionMediaScope::All).await;
    let owner = state.content_access.as_ref().unwrap().permitted_library_ids[0];
    let scope = CollectionMediaScope::Library {
        library_id: owner,
        media_types: vec![],
    };
    let w = collections_tab_mut(&mut state)
        .workspaces
        .get_mut(&id)
        .unwrap();
    w.cancel_edit();
    let mut published = w.published().unwrap().clone();
    published.detail.summary.media_scope = scope.clone();
    w.observe(published).unwrap();
    w.begin_edit().unwrap();
    let original = w.clone();
    let (url, server) = seed_http_fixture_scoped(
        state.content_access.clone().unwrap().snapshot().clone(),
        Some(MediaTypeFilter::Series),
        Some(owner),
    );
    let client = Arc::new(ferrex_player_api::ApiClient::new(url.clone()));
    client
        .set_token(Some(ferrex_core::player_prelude::AuthToken {
            access_token: "type-fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: None,
            scope: Default::default(),
        }))
        .await;
    state.server_url = url;
    state.api_service = Arc::new(
        ferrex_player_api::adapters::api_client_adapter::ApiClientAdapter::new(
            client,
        ),
    );
    collections::sync_collection_account(&mut state);
    let tab = collections_tab_mut(&mut state);
    tab.summaries
        .push(original.published().unwrap().detail.summary.clone());
    tab.workspaces.insert(id, original.clone());
    let _ = update(&mut state, id, CandidateAction::Open);
    let task = collections::update_collections_ui(
        &mut state,
        M::Workspace {
            collection_id: id,
            command: C::CandidateMediaType(CandidateMediaType::Series),
        },
    )
    .task;
    complete(&mut state, task).await;
    let w = &collections_tab(&state).unwrap().workspaces[&id];
    assert!(
        w.candidates.as_ref().unwrap().error.is_none(),
        "{:?}",
        w.candidates.as_ref().unwrap().error
    );
    let rows = w.library_input().unwrap().rows;
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|row| matches!(row.media_id, MediaID::Series(_)))
    );
    assert_eq!(
        w.draft.as_ref().unwrap().definition.summary.media_scope,
        scope
    );
    assert_eq!(w.published(), original.published());
    let journal = server.join().unwrap();
    assert_eq!(journal.len(), 3);
    assert!(
        journal[0].0.ends_with("/indices/capabilities")
            && journal[1].0.ends_with("/indices/all")
            && journal[2].0.ends_with("cards:resolve"),
        "{:?}",
        journal
            .iter()
            .map(|(path, _)| path.as_str())
            .collect::<Vec<_>>()
    );
    assert!(
        journal
            .iter()
            .all(|(path, _)| !path.contains("references:resolve"))
    );
}
