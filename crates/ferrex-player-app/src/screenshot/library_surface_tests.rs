//! Real production navigation/reducer/render journey over declared isolated media.
use super::collection_save_tests::{Step, stage};
use super::*;
use ferrex_core::player_prelude::{LibraryType, MediaID};
use ferrex_player_ui::domains::ui::{
    library_ui::LibraryUiMessage,
    shell_ui::{Destination, Scope, UiShellMessage},
    types::ViewState,
    views::library_surface::{SurfaceId, ViewMode},
};

fn shell(message: UiShellMessage) -> Step<'static> {
    Step::Message(DomainMessage::Ui(message.into()))
}

#[test]
#[ignore = "native renderer and isolated XDG required"]
fn native_library_surface_entry_detail_collection_return() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("capture directory"),
    );
    fs::create_dir_all(&output).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state =
        PlayerScenario::DesktopCollectionsManualEditor.build(&config);
    let collection = match state.domains.ui.state.view {
        ViewState::CollectionDetail { collection_id } => collection_id,
        _ => panic!("collection fixture"),
    };
    // Explicit fixture provenance: these installed carts are locally known; the
    // receipt deliberately makes no server-exhaustiveness claim.
    let grant = state.content_access.clone().unwrap();
    let receipts = state
        .domains
        .library
        .state
        .libraries
        .iter()
        .map(|l| {
            (
                l.id,
                ferrex_player_repository::CatalogueReceipt {
                    origin: ferrex_player_repository::CatalogueOrigin::Online,
                    authority: Some(grant.snapshot().clone()),
                    ..Default::default()
                },
            )
        })
        .collect();
    state
        .media_repo
        .write()
        .as_mut()
        .unwrap()
        .set_catalogue_receipts(receipts);
    let library = state
        .domains
        .library
        .state
        .libraries
        .iter()
        .find(|l| l.library_type == LibraryType::Movies)
        .unwrap()
        .id;
    let cards =
        ferrex_player_ui::domains::ui::views::library::catalogue_cards(&state)
            .unwrap();
    assert!(
        !cards.is_empty(),
        "fixture must drive real catalogue presentation"
    );
    let movie = cards
        .iter()
        .find_map(|c| match c.media?.media_id {
            MediaID::Movie(id) => Some(id),
            _ => None,
        })
        .unwrap();
    state = stage(
        state,
        &[
            shell(UiShellMessage::SelectDestination(Destination::Home)),
            Step::Message(DomainMessage::Ui(
                LibraryUiMessage::SetViewMode(
                    SurfaceId::BrowseAll,
                    ViewMode::Posters,
                )
                .into(),
            )),
        ],
        &output.join("01-home-entry.png"),
        Size::new(1440.0, 900.0),
    );
    state = stage(
        state,
        &[Step::Input("click (96,32)")],
        &output.join("01b-browse-library.png"),
        Size::new(1440.0, 900.0),
    );
    assert_eq!(state.domains.ui.state.scope, Scope::Library(library));
    // The header opens the last library. Enter All explicitly before
    // checking its combined navigation stack and view preference.
    state = stage(
        state,
        &[shell(UiShellMessage::SelectScope(Scope::BrowseAll))],
        &output.join("02-browse-all-posters.png"),
        Size::new(1440.0, 900.0),
    );
    assert_eq!(state.domains.ui.state.scope, Scope::BrowseAll);
    state = stage(
        state,
        &[
            Step::Input("move (150,400)"),
            Step::Input("click right"),
            Step::Frames(64),
        ],
        &output.join("02b-poster-backface.png"),
        Size::new(1440.0, 900.0),
    );
    let flipped = state
        .domains
        .ui
        .state
        .poster_menu_open
        .clone()
        .expect("production right-click opens poster backface");
    assert!(
        state.domains.ui.state.poster_menu_states[&flipped]
            .angle
            .cos()
            < -0.95
    );
    let close_flip = DomainMessage::Ui(
        ferrex_player_ui::domains::ui::messages::UiMessage::PosterMenu(
            ferrex_player_ui::domains::ui::menu::PosterMenuMessage::Close(
                flipped,
            ),
        ),
    );

    state = stage(
        state,
        &[
            Step::Message(close_flip),
            Step::Frames(64),
            Step::Input("click \"Wide\""),
        ],
        &output.join("03-browse-all-wide-short.png"),
        Size::new(900.0, 600.0),
    );
    assert_eq!(
        state.domains.ui.state.library_surfaces.preferences.browse,
        ViewMode::Wide
    );
    state = stage(
        state,
        &[
            shell(UiShellMessage::SelectDestination(Destination::Browse(
                library,
            ))),
            shell(UiShellMessage::ViewMovieDetails(movie)),
            shell(UiShellMessage::NavigateBack),
        ],
        &output.join("04-library-detail-return-wide.png"),
        Size::new(1440.0, 900.0),
    );
    assert_eq!(state.domains.ui.state.scope, Scope::Library(library));
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    state = stage(
        state,
        &[shell(UiShellMessage::ViewCollection(collection))],
        &output.join("05-opened-collection.png"),
        Size::new(1440.0, 900.0),
    );
    assert_eq!(state.domains.ui.state.scope, Scope::Collections);
    state = stage(
        state,
        &[
            shell(UiShellMessage::ViewMovieDetails(movie)),
            shell(UiShellMessage::NavigateBack),
        ],
        &output.join("06-collection-detail-return.png"),
        Size::new(900.0, 600.0),
    );
    assert!(
        matches!(state.domains.ui.state.view,ViewState::CollectionDetail{collection_id} if collection_id==collection)
    );
    state = stage(
        state,
        &[
            shell(UiShellMessage::NavigateBack),
            Step::Message(DomainMessage::Ui(
                LibraryUiMessage::SetViewMode(
                    SurfaceId::Library(library),
                    ViewMode::Posters,
                )
                .into(),
            )),
        ],
        &output.join("07-library-caller-posters-short.png"),
        Size::new(900.0, 600.0),
    );
    assert_eq!(state.domains.ui.state.scope, Scope::Library(library));
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    state = stage(
        state,
        &[
            shell(UiShellMessage::SelectScope(Scope::BrowseAll)),
            shell(UiShellMessage::ViewCollection(collection)),
            shell(UiShellMessage::NavigateBack),
        ],
        &output.join("08-browse-all-collection-return.png"),
        Size::new(1440.0, 900.0),
    );
    assert_eq!(state.domains.ui.state.scope, Scope::BrowseAll);
    // Missing art uses a real qualified record with absent IIDs, not a broken URL.
    if let Ok(ferrex_core::player_prelude::Media::Movie(mut missing)) = state
        .domains
        .ui
        .state
        .repo_accessor
        .get(&MediaID::Movie(movie))
    {
        missing.details.primary_poster_iid = None;
        missing.details.primary_backdrop_iid = None;
        state
            .domains
            .library
            .state
            .repo_accessor
            .upsert(
                ferrex_core::player_prelude::Media::Movie(missing),
                &library,
            )
            .unwrap();
        state.domains.ui.state.movie_yoke_cache.remove(&movie.0);
    }
    state = stage(
        state,
        &[Step::Message(DomainMessage::Ui(
            LibraryUiMessage::SetViewMode(SurfaceId::BrowseAll, ViewMode::Wide)
                .into(),
        ))],
        &output.join("08b-missing-art-wide.png"),
        Size::new(900.0, 600.0),
    );
    state = stage(
        state,
        &[shell(UiShellMessage::OpenSearchOverlayWithSeed(
            "Quiet science fiction".into(),
        ))],
        &output.join("09-discovery-caller-entry.png"),
        Size::new(1440.0, 900.0),
    );
    // Declared read-only Discovery proposal fixture. No Journal, recovery command,
    // API submission or inference is manufactured. The exercised behavior is the
    // production child-navigation/restore of that existing caller.
    use ferrex_core::api::types::semantic_discovery::{
        DiscoveryProposal, DiscoveryRequest,
    };
    let proposal_id = uuid::Uuid::new_v4();
    let grant = state.content_access.clone().unwrap();
    state.domains.search.state.discovery = Some(DiscoveryProposal {
        selection_contract_version: None,
        eligibility: None,
        query_plan: None,
        evaluation: None,
        id: proposal_id,
        run_id: uuid::Uuid::new_v4(),
        owner_id: grant.account_id,
        server_id: grant.server_id,
        policy_revision: grant.policy_revision,
        corpus_revision: grant.corpus_revision,
        request: DiscoveryRequest {
            request_id: uuid::Uuid::new_v4(),
            pipeline: Default::default(),
            prompt: "Quiet science fiction".into(),
            library_ids: vec![library],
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
        choices: vec![],
        notices: vec![],
        model: "declared native navigation fixture".into(),
    });
    let generation = state.domains.search.state.generation;
    let session = state.domains.ui.state.search_sessions.active;
    state = stage(
        state,
        &[
            shell(UiShellMessage::ViewCollection(collection)),
            shell(UiShellMessage::NavigateBack),
        ],
        &output.join("10-discovery-collection-return.png"),
        Size::new(900.0, 600.0),
    );
    assert!(state.domains.search.state.presentation.is_open());
    assert_eq!(state.domains.search.state.query, "Quiet science fiction");
    assert_eq!(state.domains.search.state.generation, generation);
    assert_eq!(state.domains.ui.state.search_sessions.active, session);
    assert_eq!(
        state.domains.search.state.discovery.as_ref().unwrap().id,
        proposal_id
    );
}

#[test]
#[ignore = "native renderer, isolated XDG and existing curated cinema assets required"]
fn native_library_surface_curated_art_reference() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("capture directory"),
    );
    fs::create_dir_all(&output).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state = PlayerScenario::DesktopAtmosphereLibrary.build(&config);
    let grant = state.content_access.clone().unwrap();
    let receipts = state
        .domains
        .library
        .state
        .libraries
        .iter()
        .map(|l| {
            (
                l.id,
                ferrex_player_repository::CatalogueReceipt {
                    origin: ferrex_player_repository::CatalogueOrigin::Online,
                    authority: Some(grant.snapshot().clone()),
                    ..Default::default()
                },
            )
        })
        .collect();
    state
        .media_repo
        .write()
        .as_mut()
        .unwrap()
        .set_catalogue_receipts(receipts);
    assert!(
        ferrex_player_ui::domains::ui::views::library::catalogue_cards(&state)
            .unwrap()
            .len()
            >= 7
    );
    state = stage(
        state,
        &[
            // Exercise the combined catalogue explicitly. The primary Browse
            // destination resolves to one concrete library.
            shell(UiShellMessage::SelectScope(Scope::BrowseAll)),
            Step::Message(DomainMessage::Ui(
                LibraryUiMessage::SetViewMode(
                    SurfaceId::BrowseAll,
                    ViewMode::Posters,
                )
                .into(),
            )),
        ],
        &output.join("11-curated-posters-desktop.png"),
        Size::new(1440.0, 900.0),
    );
    state = stage(
        state,
        &[Step::Input("click \"Wide\"")],
        &output.join("12-curated-wide-desktop.png"),
        Size::new(1440.0, 900.0),
    );
    state = stage(
        state,
        &[],
        &output.join("13-curated-wide-short.png"),
        Size::new(900.0, 600.0),
    );
    state = stage(
        state,
        &[Step::Input("click \"Posters\"")],
        &output.join("14-curated-posters-short.png"),
        Size::new(900.0, 600.0),
    );
    assert_eq!(state.domains.ui.state.scope, Scope::BrowseAll);
}

#[test]
#[ignore = "native renderer and isolated XDG required"]
fn native_library_surface_post_save_collection_return() {
    use ferrex_player_ui::domains::ui::{
        collection_save::SavePhase, tabs::TabId,
    };
    use ferrex_player_ui::infra::testing::stubs::TestApiService;
    use std::sync::Arc;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output =
        PathBuf::from(std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap());
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let mut state = PlayerScenario::DesktopMovieDetail.build(&config);
    let account = state.content_access.as_deref().unwrap().account_id;
    crate::app::presets::own_collections(&api, account);
    api.set_content_access_snapshot(state.content_access.as_deref().cloned());
    state.api_service = api.clone();
    let origin = format!("{:?}", state.domains.ui.state.view);
    let scope = state.domains.ui.state.scope;
    let tab = state.tab_manager.active_tab_id();
    let library = state.domains.ui.state.current_library_id;
    let depth = (state.domains.ui.state.navigation.depth() as usize - 1);
    let size = Size::new(1440.0, 900.0);
    state = stage(
        state,
        &[],
        &output.join("15a-post-save-detail-entry.png"),
        size,
    );
    state = stage(
        state,
        &[
            Step::Input("click \"Save\""),
            Step::Input("type enter"),
            Step::Input("type tab"),
            Step::Input("type enter"),
        ],
        &output.join("15-post-save-receipt.png"),
        size,
    );
    assert_eq!(
        state.domains.ui.state.collection_save.outcome(),
        Some(SavePhase::Done)
    );
    assert_eq!(api.collection_add_attempts(), 1);
    let collection = state.domains.ui.state.collection_save.selected().unwrap();
    let MediaID::Movie(movie) =
        state.domains.ui.state.collection_save.media_id().unwrap()
    else {
        panic!("movie fixture")
    };
    state = stage(
        state,
        &[Step::Input("click \"View Sample Collection\"")],
        &output.join("16-post-save-collection.png"),
        size,
    );
    assert_eq!(state.domains.ui.state.scope, Scope::Collections);
    assert_eq!(state.tab_manager.active_tab_id(), TabId::Collections);
    assert!(
        matches!(state.domains.ui.state.view, ViewState::CollectionDetail { collection_id } if collection_id == collection)
    );
    let workspace =
        &ferrex_player_ui::domains::ui::collections::collections_tab(&state)
            .unwrap()
            .workspaces[&collection];
    let published = workspace.published().expect("fenced Revisit observed");
    assert_eq!(published.detail.summary.identity.id, collection);
    assert!(
        !published.complete,
        "paginated reads are not an atomic edit snapshot"
    );
    assert!(state.domains.ui.state.collection_save.can_undo());
    state = stage(
        state,
        &[
            shell(UiShellMessage::ViewMovieDetails(movie)),
            shell(UiShellMessage::NavigateBack),
        ],
        &output.join("17-post-save-nested-return.png"),
        Size::new(900.0, 600.0),
    );
    assert!(
        matches!(state.domains.ui.state.view, ViewState::CollectionDetail { collection_id } if collection_id == collection)
    );
    assert_eq!(state.domains.ui.state.scope, Scope::Collections);
    state = stage(
        state,
        &[shell(UiShellMessage::NavigateBack)],
        &output.join("18-post-save-caller-return.png"),
        size,
    );
    assert_eq!(format!("{:?}", state.domains.ui.state.view), origin);
    assert_eq!(state.domains.ui.state.scope, scope);
    assert_eq!(state.tab_manager.active_tab_id(), tab);
    assert_eq!(state.domains.ui.state.current_library_id, library);
    assert_eq!(
        (state.domains.ui.state.navigation.depth() as usize - 1),
        depth
    );
    assert!(state.domains.ui.state.collection_save.can_undo());
    assert_eq!(api.collection_add_attempts(), 1);
}

/// Opt-in real-service acceptance. This adapter observes the ordinary program;
/// it never installs a preset, stub API, catalogue, callback result, or token.
mod service_journey {
    use super::*;
    use collections::state::BrowseSavePhase;
    use ferrex_player_ui::domains::ui::{
        collections,
        tabs::{TabId, TabState},
    };
    use serde_json::{Value, json};
    use std::{cell::RefCell, rc::Rc};

    #[derive(Clone)]
    enum JourneyMessage {
        Production(DomainMessage),
        HomeAction {
            media: MediaID,
            library: ferrex_core::player_prelude::LibraryId,
            button: ferrex_player_ui::domains::ui::views::library_surface::WideAction,
        },
        EvictCollectionCache(
            ferrex_core::api::types::collections::CollectionId,
        ),
    }
    impl From<DomainMessage> for JourneyMessage {
        fn from(message: DomainMessage) -> Self {
            Self::Production(message)
        }
    }
    struct ServiceHarness<P> {
        inner: P,
        library: ferrex_core::player_prelude::LibraryId,
        latest: Rc<RefCell<Value>>,
        scrolls: RefCell<Vec<(iced::widget::Id, f32, f32)>>,
        extra: Box<dyn Fn(&State) -> Value>,
    }
    fn filter_event(message: &DomainMessage) -> Option<Value> {
        match message {
            DomainMessage::ContentScoped { message, .. } => {
                filter_event(message)
            }
            DomainMessage::Ui(
                ferrex_player_ui::domains::ui::messages::UiMessage::Library(
                    message,
                ),
            ) => Some(match message {
                LibraryUiMessage::ApplyFilteredPositions(
                    _,
                    hash,
                    request,
                    positions,
                ) => {
                    json!({"event":"filtered_response","hash":hash,"request":request,"count":positions.len()})
                }
                LibraryUiMessage::SortedIndexFailed(_, request, error) => {
                    json!({"event":"filter_failed","request":request,"error":error})
                }
                LibraryUiMessage::ApplyFilters => {
                    json!({"event":"apply_filters"})
                }
                _ => return None,
            }),
            _ => None,
        }
    }
    impl<P> ServiceHarness<P> {
        fn observe(&self, state: &State) {
            let ids = match state
                .tab_manager
                .get_tab(TabId::Library(self.library))
            {
                Some(TabState::Library(tab)) => tab.cached_index_ids.clone(),
                _ => vec![],
            };
            let surfaces =
                ferrex_player_ui::domains::ui::views::library_surface::retained(
                    state,
                );
            *self.scrolls.borrow_mut() = surfaces
                .surfaces
                .values()
                .map(|s| (s.scroll_id.clone(), 0.0, s.scroll_y))
                .chain(crate::app::native_service_qa::home::scrolls(state))
                .collect();
            let scroll = surfaces
                .surfaces
                .get(&SurfaceId::Library(self.library))
                .map_or(0.0, |s| s.scroll_y);
            let draft = collections::collections_tab(state)
                .and_then(|tab| tab.browse_save.as_ref());
            let phase = draft.map(|d| match &d.phase {
                BrowseSavePhase::Loading => "loading",
                BrowseSavePhase::Ready { .. } => "ready",
                BrowseSavePhase::Submitting { .. } => "submitting",
                BrowseSavePhase::Unknown { .. } => "unknown",
                BrowseSavePhase::Saved(_) => "saved",
                BrowseSavePhase::Failed(_) => "failed",
            });
            let receipt = draft.and_then(|d| match &d.phase {
                BrowseSavePhase::Saved(r) => Some(json!(r)),
                _ => None,
            });
            let preview_count = draft.and_then(|d| match &d.phase {
                BrowseSavePhase::Ready { preview, .. } => {
                    Some(preview.observation.member_count)
                }
                _ => None,
            });
            let (collection, members) = match state.domains.ui.state.view {
                ViewState::CollectionDetail { collection_id } => (
                    Some(collection_id),
                    collections::collections_tab(state)
                        .and_then(|t| t.workspaces.get(&collection_id))
                        .and_then(|w| w.published())
                        .map(|p| {
                            p.members
                                .iter()
                                .map(|m| m.media_id)
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default(),
                ),
                _ => (None, vec![]),
            };
            let observation = json!({
                "extra":(self.extra)(state),
                "window_size":[state.window_size.width,state.window_size.height],
                "filter_events":self.latest.borrow().get("filter_events").cloned().unwrap_or_else(||json!([])),
                "selected_resolution":format!("{:?}",state.domains.ui.state.selected_resolution),
                "ui_error":state.domains.ui.state.error_message,
                "authenticated":state.is_authenticated,
                "preauth":matches!(state.domains.auth.state.auth_flow, ferrex_player_auth::types::AuthenticationFlow::PreAuthLogin{..}),
                "grant":state.content_access.as_ref().map(|g|json!({"account_id":g.account_id,"server_id":g.server_id})),
                "library_count":state.domains.library.state.libraries.len(), "ids":ids,
                "scope":format!("{:?}",state.domains.ui.state.scope),
                "library_view":matches!(state.domains.ui.state.view,ViewState::Library),
                "history_depth":(state.domains.ui.state.navigation.depth() as usize - 1), "scroll_y":scroll,
                "history":format!("{:?}",state.domains.ui.state.navigation.view()),
                "view_mode":surfaces.preferences.mode(SurfaceId::Library(self.library)),
                "anchor":surfaces.surfaces.get(&SurfaceId::Library(self.library)).and_then(|s|s.anchor.as_ref()).map(|k|k.0.clone()),
                "browse_query":ferrex_player_ui::domains::ui::library_ui::browse_query_view(state),
                "cached_collection_ids":collections::collections_tab(state).map(|t|t.workspaces.keys().collect::<Vec<_>>()),
                "movie_detail":matches!(state.domains.ui.state.view,ViewState::MovieDetail{..}),
                "phase":phase,"modal_visible":collections::authoring::browse_save_visible(state),
                "query":draft.map(|d|json!(d.input)),"preview_count":preview_count,
                "receipt":receipt,"collection_id":collection,"members":members,
            });
            *self.latest.borrow_mut() = observation;
        }
    }
    impl<P: Program<State = State, Message = DomainMessage, Theme = Theme>>
        Program for ServiceHarness<P>
    where
        P::Renderer: 'static,
    {
        type State = State;
        type Message = JourneyMessage;
        type Theme = Theme;
        type Renderer = P::Renderer;
        type Executor = P::Executor;
        fn name() -> &'static str {
            P::name()
        }
        fn settings(&self) -> iced_test::core::Settings {
            self.inner.settings()
        }
        fn window(&self) -> Option<window::Settings> {
            self.inner.window()
        }
        fn boot(&self) -> (State, iced::Task<JourneyMessage>) {
            let result = self.inner.boot();
            self.observe(&result.0);
            (result.0, result.1.map(JourneyMessage::Production))
        }
        fn update(
            &self,
            state: &mut State,
            message: JourneyMessage,
        ) -> iced::Task<JourneyMessage> {
            let message = match message {
                JourneyMessage::HomeAction {
                    media,
                    library,
                    button,
                } => JourneyMessage::Production(
                    crate::app::native_service_qa::home::action(
                        state, media, library, button,
                    )
                    .expect("current authority-fenced Home action"),
                ),
                message => message,
            };
            let JourneyMessage::Production(message) = message else {
                let JourneyMessage::EvictCollectionCache(id) = message else {
                    unreachable!()
                };
                let Some(TabState::Collections(tab)) =
                    state.tab_manager.get_tab_mut(TabId::Collections)
                else {
                    panic!("existing collection cache")
                };
                tab.detail_states.remove(&id);
                tab.item_states.remove(&id);
                tab.workspaces.remove(&id);
                self.observe(state);
                return iced::Task::none();
            };
            if let Some(event) = filter_event(&message) {
                let mut latest = self.latest.borrow_mut();
                if latest.get("filter_events").is_none() {
                    latest["filter_events"] = json!([]);
                }
                let events = latest["filter_events"].as_array_mut().unwrap();
                assert!(
                    events.len() < 256,
                    "bounded service journey event history"
                );
                events.push(event);
            }
            let task = self.inner.update(state, message);
            self.observe(state);
            task.map(JourneyMessage::Production)
        }
        fn view<'a>(
            &self,
            state: &'a State,
            window: window::Id,
        ) -> iced::Element<'a, JourneyMessage, Theme, Self::Renderer> {
            self.inner
                .view(state, window)
                .map(JourneyMessage::Production)
        }
        fn subscription(
            &self,
            state: &State,
        ) -> iced::Subscription<JourneyMessage> {
            self.inner
                .subscription(state)
                .map(JourneyMessage::Production)
        }
        fn theme(&self, state: &State, window: window::Id) -> Option<Theme> {
            self.inner.theme(state, window)
        }
        fn style(
            &self,
            state: &State,
            theme: &Theme,
        ) -> iced_test::core::theme::Style {
            self.inner.style(state, theme)
        }
        fn scale_factor(&self, state: &State, window: window::Id) -> f32 {
            self.inner.scale_factor(state, window)
        }
    }

    /// Bounded waits drain only genuine runtime outputs. A failed/unknown Save
    /// stops the journey; it never resubmits an operation.
    fn until<
        P: Program<State = State, Message = DomainMessage, Theme = Theme>
            + 'static,
    >(
        emulator: &mut Emulator<ServiceHarness<P>>,
        program: &ServiceHarness<P>,
        receiver: &mut mpsc::Receiver<Event<ServiceHarness<P>>>,
        latest: &RefCell<Value>,
        deadline: Instant,
        label: &str,
        predicate: impl Fn(&Value) -> bool,
    ) where
        P::Renderer: 'static,
    {
        let stage_deadline =
            (Instant::now() + Duration::from_secs(20)).min(deadline);
        let mut renderer = None;
        let mut cache = iced_test::runtime::user_interface::Cache::default();
        loop {
            assert!(
                Instant::now() < stage_deadline,
                "bounded native stage failed: {label}; sanitized state={}",
                latest.borrow()
            );
            drain_available(emulator, program, receiver, None)
                .expect("native runtime action");
            // A real Home native layout publishes measurement messages on redraw.
            // Feed these messages through the same program instead of dropping
            // them in the headless renderer. Cache lifetime is this bounded wait.
            let home_layout = latest.borrow()["scope"] == "Home"
                && latest.borrow()["library_view"] == true;
            if home_layout {
                let (width, height) = {
                    let state = latest.borrow();
                    (
                        state["window_size"][0].as_f64().unwrap() as f32,
                        state["window_size"][1].as_f64().unwrap() as f32,
                    )
                };
                assert!(
                    width.is_finite()
                        && height.is_finite()
                        && width > 0.0
                        && height > 0.0
                        && width <= 1920.0
                        && height <= 1200.0,
                    "bounded Home layout extent"
                );
                let renderer =
                    renderer.get_or_insert_with(|| capture_renderer(program));
                let (next, messages, _) = native_frame(
                    emulator,
                    program,
                    renderer,
                    cache,
                    Size::new(width, height),
                    false,
                );
                cache = next;
                for message in messages {
                    emulator.update(program, message);
                }
            }
            assert!(
                Instant::now() < stage_deadline,
                "late native stage: {label}"
            );
            if predicate(&latest.borrow()) {
                return;
            }
            thread::sleep(Duration::from_millis(if home_layout {
                20
            } else {
                5
            }));
        }
    }
    fn send<P: Program<Message = JourneyMessage> + 'static>(
        emulator: &mut Emulator<P>,
        program: &P,
        message: DomainMessage,
    ) {
        emulator.update(program, JourneyMessage::Production(message));
    }
    fn input<P: Program + 'static>(
        emulator: &mut Emulator<P>,
        program: &P,
        receiver: &mut mpsc::Receiver<Event<P>>,
        instruction: &str,
    ) {
        emulator.run(
            program,
            iced_test::Instruction::parse(instruction)
                .expect("native instruction"),
        );
        settle(emulator, program, receiver, 150).expect("native input");
    }
    fn checkpoint(
        path: &Path,
        label: &str,
        latest: &RefCell<Value>,
        trace: &mut Vec<Value>,
    ) {
        assert!(trace.len() < 64, "bounded service journey checkpoints");
        trace.push(json!({"stage":label,"state":latest.borrow().clone()}));
        let bytes = serde_json::to_vec_pretty(trace).unwrap();
        assert!(
            bytes.len() <= 8 * 1024 * 1024,
            "bounded service journey trace bytes"
        );
        fs::write(path, bytes).expect("sanitized trace");
    }

    // This local layout cache preserves measurement publication state between
    // frames. The emulator's actual widget/focus cache remains owned by it.
    fn capture_renderer<P: Program>(program: &P) -> P::Renderer {
        use iced_test::core::renderer::Headless;
        let settings = program.settings();
        executor::block_on(P::Renderer::new(
            settings.default_font,
            settings.default_text_size,
            None,
        ))
        .expect("native capture renderer")
    }
    fn native_frame<
        P: Program<State = State, Message = DomainMessage, Theme = Theme>
            + 'static,
    >(
        emulator: &Emulator<ServiceHarness<P>>,
        program: &ServiceHarness<P>,
        renderer: &mut P::Renderer,
        cache: iced_test::runtime::user_interface::Cache,
        size: Size,
        screenshot: bool,
    ) -> (
        iced_test::runtime::user_interface::Cache,
        Vec<JourneyMessage>,
        Vec<u8>,
    )
    where
        P::Renderer: 'static,
    {
        use iced_test::{
            core::{clipboard, mouse, renderer::Headless},
            runtime::UserInterface,
        };
        let theme = emulator.theme(program).unwrap();
        let style = iced_test::core::theme::Base::base(&theme);
        let mut ui =
            UserInterface::build(emulator.view(program), size, cache, renderer);
        for (id, x, y) in program.scrolls.borrow().iter() {
            let mut operation=iced_test::core::widget::operation::scrollable::scroll_to(id.clone(),
                iced_test::core::widget::operation::scrollable::AbsoluteOffset{x:Some(*x),y:Some(*y)});
            ui.operate(renderer, &mut operation);
        }
        let mut messages = vec![];
        ui.update(
            &[iced_test::core::Event::Window(
                window::Event::RedrawRequested(Instant::now()),
            )],
            mouse::Cursor::Unavailable,
            renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        assert!(messages.len() <= 32, "bounded native layout message batch");
        let rgba = if screenshot {
            ui.draw(
                renderer,
                &theme,
                &iced_test::core::renderer::Style {
                    text_color: style.text_color,
                },
                mouse::Cursor::Unavailable,
            );
            renderer.screenshot(
                iced_test::core::Size::new(
                    size.width as u32,
                    size.height as u32,
                ),
                1.0,
                style.background_color,
            )
        } else {
            vec![]
        };
        (ui.into_cache(), messages, rgba)
    }
    fn capture<
        P: Program<State = State, Message = DomainMessage, Theme = Theme>
            + 'static,
    >(
        emulator: &mut Emulator<ServiceHarness<P>>,
        program: &ServiceHarness<P>,
        path: &Path,
        size: Size,
    ) where
        P::Renderer: 'static,
    {
        assert!(
            size.width > 0.0
                && size.height > 0.0
                && size.width <= 1920.0
                && size.height <= 1200.0,
            "bounded native capture extent"
        );
        let mut renderer = capture_renderer(program);
        let mut cache = iced_test::runtime::user_interface::Cache::default();
        let mut rgba = vec![];
        for _ in 0..3 {
            let (next, messages, pixels) = native_frame(
                emulator,
                program,
                &mut renderer,
                cache,
                size,
                true,
            );
            cache = next;
            rgba = pixels;
            for message in messages {
                emulator.update(program, message);
            }
            thread::sleep(Duration::from_millis(40));
        }
        write_png(
            path,
            &window::Screenshot {
                rgba: rgba.into(),
                size: iced_test::core::Size::new(
                    size.width as u32,
                    size.height as u32,
                ),
                scale_factor: 1.0,
            },
        )
        .expect("headless UI PNG; excludes actual video/display presentation");
    }

    #[test]
    #[ignore = "explicit isolated real service, private credentials, native renderer and one-write authorization required"]
    fn native_library_surface_real_service_save_reopen_back() {
        use ferrex_core::player_prelude::{LibraryId, SortBy, UiResolution};
        use ferrex_player_auth::{DeviceIdentity, messages::AuthMessage};
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _context = runtime.enter();
        let manifest_path = PathBuf::from(
            std::env::var_os("FERREX_NATIVE_SERVICE_MANIFEST")
                .expect("explicit manifest"),
        );
        let manifest: Value =
            serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
        let source = std::env::var("FERREX_NATIVE_SOURCE_REVISION")
            .expect("exact frozen native source");
        assert_eq!(manifest["source_revisions"]["native"], source);
        assert_eq!(manifest["schema_version"], 1);
        let origin = manifest["origin"].as_str().unwrap();
        let port = origin
            .strip_prefix("http://127.0.0.1:")
            .expect("explicit loopback fixture")
            .parse::<u16>()
            .expect("port only");
        assert!(port > 0);
        let output = PathBuf::from(
            std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
                .expect("isolated evidence directory"),
        );
        fs::create_dir_all(&output).unwrap();
        for key in [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
        ] {
            let value = PathBuf::from(
                std::env::var_os(key).expect("isolated XDG required"),
            );
            assert!(
                value.starts_with(manifest_path.parent().unwrap()),
                "fixture-local XDG required"
            );
        }
        #[derive(Deserialize)]
        struct Credentials {
            username: String,
            password: String,
            device_id: uuid::Uuid,
        }
        let credentials_path = PathBuf::from(
            std::env::var_os("FERREX_NATIVE_SERVICE_CREDENTIALS")
                .expect("private credentials"),
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&credentials_path)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        let credentials: Credentials =
            serde_json::from_slice(&fs::read(credentials_path).unwrap())
                .expect("credential shape");
        executor::block_on(
            DeviceIdentity {
                id: credentials.device_id,
                fingerprint: format!(
                    "native-fixture-{}",
                    manifest["run_id"].as_str().unwrap()
                ),
                created_at: chrono::Utc::now(),
                name: "Isolated native service acceptance".into(),
            }
            .save(),
        )
        .expect("isolated device identity");
        let library: LibraryId =
            serde_json::from_value(manifest["library_id"].clone()).unwrap();
        let expected: Vec<MediaID> =
            serde_json::from_value(manifest["expected_order"].clone()).unwrap();
        let expected_ids = json!(
            expected
                .iter()
                .map(|id| match id {
                    MediaID::Movie(id) => id.0,
                    _ => panic!("movie fixture"),
                })
                .collect::<Vec<_>>()
        );
        let latest = Rc::new(RefCell::new(Value::Null));
        let program = ServiceHarness {
            inner: app::application(
                AppConfig::new(origin).with_test_stubs(false),
            ),
            library,
            latest: latest.clone(),
            scrolls: RefCell::new(vec![]),
            extra: Box::new(|_| Value::Null),
        };
        {
            let mut fonts =
                iced_wgpu::graphics::text::font_system().write().unwrap();
            for font in program.settings().fonts {
                fonts.load_font(font);
            }
        }
        let (sender, mut receiver) = mpsc::channel(100);
        let size = Size::new(1280.0, 900.0);
        let mut emulator =
            create_emulator(sender, &program, Mode::Immediate, size, None)
                .expect("native renderer required");
        let deadline = Instant::now() + Duration::from_secs(150);
        let trace_path = output.join("service-journey-trace.json");
        let mut trace = vec![
            json!({"source_revision":source,"run_id":manifest["run_id"],"stubs":false}),
        ];
        until(
            &mut emulator,
            &program,
            &mut receiver,
            &latest,
            deadline,
            "normal pre-auth boot",
            |s| s["preauth"] == true,
        );
        send(
            &mut emulator,
            &program,
            DomainMessage::Ui(
                UiShellMessage::MainWindowOpened(window::Id::unique()).into(),
            ),
        );
        send(
            &mut emulator,
            &program,
            DomainMessage::Ui(WindowUiMessage::WindowResized(size).into()),
        );
        drain_available(&mut emulator, &program, &mut receiver, None).unwrap();
        for message in [
            AuthMessage::PreAuthUpdateUsername(credentials.username),
            AuthMessage::UpdateCredential(credentials.password),
            AuthMessage::PreAuthSubmit,
        ] {
            send(&mut emulator, &program, DomainMessage::Auth(message));
        }
        until(
            &mut emulator,
            &program,
            &mut receiver,
            &latest,
            deadline,
            "protected login/catalogue",
            |s| {
                s["authenticated"] == true
                    && s["grant"]["account_id"] == manifest["account_id"]
                    && s["grant"]["server_id"] == manifest["server_id"]
                    && s["library_count"].as_u64().unwrap_or(0) > 0
            },
        );
        checkpoint(&trace_path, "authenticated", &latest, &mut trace);
        send(
            &mut emulator,
            &program,
            DomainMessage::Ui(
                UiShellMessage::SelectScope(Scope::Library(library)).into(),
            ),
        );
        send(
            &mut emulator,
            &program,
            DomainMessage::Ui(
                LibraryUiMessage::SetViewMode(
                    SurfaceId::Library(library),
                    ViewMode::Wide,
                )
                .into(),
            ),
        );
        until(
            &mut emulator,
            &program,
            &mut receiver,
            &latest,
            deadline,
            "real hydrated catalogue",
            |s| s["ids"].as_array().is_some_and(|ids| ids.len() == 24),
        );
        for message in [
            LibraryUiMessage::SetSortBy(SortBy::FileSize),
            LibraryUiMessage::SetFilterResolution(UiResolution::FHD1080),
            LibraryUiMessage::ApplyFilters,
        ] {
            send(&mut emulator, &program, DomainMessage::Ui(message.into()));
        }
        until(
            &mut emulator,
            &program,
            &mut receiver,
            &latest,
            deadline,
            "accepted protected filter order",
            |s| s["ids"] == expected_ids,
        );
        capture(
            &mut emulator,
            &program,
            &output.join("service-01-filtered-library.png"),
            size,
        );
        // Native scrollbar track click establishes a real nonzero caller offset.
        let scroll_x = size.width
            - ferrex_player_ui::domains::ui::views::library_surface::view::content_inset(
                size.width, 1.0,
            )
            - 3.0;
        input(
            &mut emulator,
            &program,
            &mut receiver,
            &format!("click ({scroll_x}, 650)"),
        );
        until(
            &mut emulator,
            &program,
            &mut receiver,
            &latest,
            deadline,
            "nonzero Browse scroll",
            |s| s["scroll_y"].as_f64().unwrap_or(0.0) > 1.0,
        );
        send(
            &mut emulator,
            &program,
            DomainMessage::Ui(
                LibraryUiMessage::SetFilterResolution(UiResolution::HD720)
                    .into(),
            ),
        );
        assert_eq!(latest.borrow()["ids"], expected_ids);
        assert_eq!(
            latest.borrow()["browse_query"]["applied"],
            manifest["expected_query"]
        );
        assert_ne!(
            latest.borrow()["browse_query"]["draft"],
            manifest["expected_query"]["filters"]
        );
        let caller = latest.borrow().clone();
        checkpoint(&trace_path, "accepted-browse-caller", &latest, &mut trace);
        let receipt = if let Some(trace_path) =
            std::env::var_os("FERREX_NATIVE_SERVICE_RESUME_TRACE")
        {
            let saved_trace: Vec<Value> = serde_json::from_slice(
                &fs::read(trace_path).expect("prior sanitized Save trace"),
            )
            .unwrap();
            assert_eq!(saved_trace[0]["run_id"], manifest["run_id"]);
            let receipt = saved_trace
                .iter()
                .find(|step| step["stage"] == "save-outcome")
                .and_then(|step| step["state"].get("receipt"))
                .filter(|r| r["available"] == true)
                .expect("confirmed prior receipt")
                .clone();
            trace.push(json!({"stage":"read-only-continuation","save_source_revision":saved_trace[0]["source_revision"],"receipt":receipt}));
            // The receipt supplies only the expected identity. It is never
            // injected into application state; ordinary shell reads reopen it.
            let id = serde_json::from_value(receipt["collection_id"].clone())
                .unwrap();
            send(
                &mut emulator,
                &program,
                DomainMessage::Ui(UiShellMessage::ViewCollection(id).into()),
            );
            receipt
        } else {
            input(&mut emulator, &program, &mut receiver, "click (1256, 75)");
            until(
                &mut emulator,
                &program,
                &mut receiver,
                &latest,
                deadline,
                "protected preview",
                |s| s["phase"] == "ready",
            );
            capture(
                &mut emulator,
                &program,
                &output.join("service-02-preview.png"),
                size,
            );
            assert_eq!(latest.borrow()["query"], manifest["expected_query"]);
            assert_eq!(latest.borrow()["preview_count"], expected.len());
            checkpoint(&trace_path, "preview", &latest, &mut trace);
            input(
                &mut emulator,
                &program,
                &mut receiver,
                "click \"Collection name\"",
            );
            input(
                &mut emulator,
                &program,
                &mut receiver,
                &format!(
                    "type \"Native service {}\"",
                    manifest["run_id"].as_str().unwrap()
                ),
            );
            // A failed run after this boundary must be reconciled by the fixture
            // owner; a second invocation cannot create another collection.
            let marker = manifest_path
                .parent()
                .unwrap()
                .join("native-save-attempted.json");
            use std::io::Write;
            let mut file=fs::OpenOptions::new().write(true).create_new(true).open(marker).expect("one mutation per fixture; reconcile previous attempt before another run");
            file.write_all(
            serde_json::to_string(
                &json!({"run_id":manifest["run_id"],"source_revision":source}),
            )
            .unwrap()
            .as_bytes(),
        )
        .unwrap();
            file.sync_all().unwrap();
            input(
                &mut emulator,
                &program,
                &mut receiver,
                "click \"Save collection\"",
            );
            until(
                &mut emulator,
                &program,
                &mut receiver,
                &latest,
                deadline,
                "single Save receipt",
                |s| {
                    s["phase"] == "saved"
                        || s["phase"] == "failed"
                        || s["phase"] == "unknown"
                },
            );
            checkpoint(&trace_path, "save-outcome", &latest, &mut trace);
            assert_eq!(
                latest.borrow()["phase"],
                "saved",
                "no automatic retry after uncertain/failed Save"
            );
            capture(
                &mut emulator,
                &program,
                &output.join("service-03-receipt.png"),
                size,
            );
            let receipt = latest.borrow()["receipt"].clone();
            assert_eq!(receipt["member_count"], expected.len());
            assert_eq!(receipt["replayed"], false);
            input(
                &mut emulator,
                &program,
                &mut receiver,
                "click \"View collection\"",
            );
            receipt
        };
        until(
            &mut emulator,
            &program,
            &mut receiver,
            &latest,
            deadline,
            "protected reopen members",
            |s| {
                s["collection_id"] == receipt["collection_id"]
                    && s["members"] == manifest["expected_order"]
            },
        );
        capture(
            &mut emulator,
            &program,
            &output.join("service-04-collection.png"),
            size,
        );
        checkpoint(&trace_path, "reopened-collection", &latest, &mut trace);
        let collection_context = latest.borrow().clone();
        input(&mut emulator, &program, &mut receiver, "click \"Details\"");
        until(
            &mut emulator,
            &program,
            &mut receiver,
            &latest,
            deadline,
            "nested title Details",
            |s| s["movie_detail"] == true,
        );
        checkpoint(&trace_path, "nested-title-details", &latest, &mut trace);
        input(&mut emulator, &program, &mut receiver, "click (102, 32)");
        until(
            &mut emulator,
            &program,
            &mut receiver,
            &latest,
            deadline,
            "nested Back to collection",
            |s| {
                s["collection_id"] == receipt["collection_id"]
                    && s["members"] == manifest["expected_order"]
                    && s["history"] == collection_context["history"]
            },
        );
        checkpoint(
            &trace_path,
            "nested-back-to-collection",
            &latest,
            &mut trace,
        );
        input(&mut emulator, &program, &mut receiver, "click (52, 32)");
        until(
            &mut emulator,
            &program,
            &mut receiver,
            &latest,
            deadline,
            "exact Browse caller return",
            |s| {
                s["library_view"] == true
                    && s["scope"] == caller["scope"]
                    && s["history_depth"] == caller["history_depth"]
                    && s["ids"] == caller["ids"]
                    && s["view_mode"] == caller["view_mode"]
                    && s["browse_query"] == caller["browse_query"]
                    && s["anchor"] == caller["anchor"]
                    && s["history"] == caller["history"]
                    && (s["scroll_y"].as_f64().unwrap_or(0.0)
                        - caller["scroll_y"].as_f64().unwrap())
                    .abs()
                        < 1.0
            },
        );
        checkpoint(&trace_path, "back-to-exact-caller", &latest, &mut trace);
        let id =
            serde_json::from_value(receipt["collection_id"].clone()).unwrap();
        emulator.update(&program, JourneyMessage::EvictCollectionCache(id));
        checkpoint(
            &trace_path,
            "collection-cache-evicted",
            &latest,
            &mut trace,
        );
        send(
            &mut emulator,
            &program,
            DomainMessage::Ui(UiShellMessage::ViewCollection(id).into()),
        );
        until(
            &mut emulator,
            &program,
            &mut receiver,
            &latest,
            deadline,
            "same ID uncached reopen",
            |s| {
                s["collection_id"] == receipt["collection_id"]
                    && s["members"] == manifest["expected_order"]
            },
        );
        checkpoint(
            &trace_path,
            "uncached-protected-reopen",
            &latest,
            &mut trace,
        );
        input(&mut emulator, &program, &mut receiver, "click (52, 32)");
        until(
            &mut emulator,
            &program,
            &mut receiver,
            &latest,
            deadline,
            "Back after uncached reopen",
            |s| {
                s["library_view"] == true
                    && s["scope"] == caller["scope"]
                    && s["history"] == caller["history"]
                    && s["view_mode"] == caller["view_mode"]
                    && s["browse_query"] == caller["browse_query"]
                    && s["ids"] == caller["ids"]
                    && s["anchor"] == caller["anchor"]
                    && (s["scroll_y"].as_f64().unwrap_or(0.0)
                        - caller["scroll_y"].as_f64().unwrap())
                    .abs()
                        < 1.0
            },
        );
        checkpoint(
            &trace_path,
            "final-caller-after-uncached-reopen",
            &latest,
            &mut trace,
        );
        let theme = emulator.theme(&program).unwrap();
        write_png(
            &output.join("service-final-browse.png"),
            &emulator.screenshot(&program, &theme, 1.0),
        )
        .unwrap();
    }

    include!("catalog_service_journey.rs");
}
