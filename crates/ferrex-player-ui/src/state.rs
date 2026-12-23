//! Central State
//!
//! This State delegates domain-specific state to the DomainRegistry,
//! keeping only the view models and cross-cutting concerns at the top level.

use crate::{
    common::focus::FocusManager,
    domains::{
        DomainRegistry,
        auth::{AuthDomainState, AuthManager},
        library::LibraryDomainState,
        media::MediaDomainState,
        metadata::{
            ImageWakeReceiver, MetadataDomainState,
            image_service::UnifiedImageService,
        },
        player::PlayerDomain,
        search::SearchDomain,
        settings::SettingsDomainState,
        ui::{
            MotionController, UIDomainState,
            scroll_manager::ScrollPositionManager,
            shell_ui::Scope,
            tabs::{TabId, TabManager},
            views::{
                carousel::CarouselState,
                virtual_carousel::{CarouselFocus, CarouselRegistry},
            },
            windows::WindowManager,
        },
        user_management::UserManagementDomainState,
    },
    infra::{
        ServiceBuilder,
        adapters::AuthManagerAdapter,
        cache::{PlayerDiskImageCache, PlayerDiskImageCacheLimits},
        constants::layout::calculations::ScaledLayout,
        design_tokens::{ScalingContext, SizeProvider},
        repository::{
            accessor::{Accessor, ReadOnly, ReadWrite},
            media_repo::MediaRepo,
            yoke_cache::YokeCache,
        },
        runtime_config::RuntimeConfig,
        shader_widgets::background::state::BackgroundShaderState,
    },
};
use ferrex_player_api::{
    ApiClient, ApiClientAdapter,
    services::{
        api::ApiService, settings::SettingsApiAdapter,
        user_management::UserAdminApiAdapter,
    },
};

#[cfg(feature = "unimplemented")]
use crate::domains::streaming::StreamingDomainState;
#[cfg(feature = "unimplemented")]
use ferrex_player_api::services::streaming::StreamingApiAdapter;

use ferrex_core::player_prelude::{
    LibraryId, SortBy, SortOrder, UiResolution, UiWatchStatus,
};
use ferrex_player_repository::PlayerDiskMediaRepoCache;

use parking_lot::{RwLock as StdRwLock, lock_api::RwLock};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InterfaceMode {
    #[default]
    Desktop,
    TenFoot,
}

impl InterfaceMode {
    pub fn is_tenfoot(self) -> bool {
        matches!(self, Self::TenFoot)
    }

    pub fn toggled(self) -> Self {
        match self {
            Self::Desktop => Self::TenFoot,
            Self::TenFoot => Self::Desktop,
        }
    }
}

/// Application state - refactored to use domain-driven architecture
#[derive(Debug)]
pub struct State {
    /// Process-local quit, owned by the desktop app independently of login.
    pub app_quit: Option<crate::common::quit::State>,
    pub endpoint: crate::endpoint::Lifetime,
    /// The connection lifecycle: the only source of the session's authority.
    pub connection: crate::connection::ConnectionHost,
    pub(crate) companion_api: ApiClient,
    pub(crate) remote: crate::remote::Owner,
    pub(crate) live_target: crate::live_target::Dormant,
    pub playback_runtime: crate::playback_runtime::Runtime,
    pub(crate) catalog: crate::domains::ui::catalog::Controller,
    pub(crate) ordinary_playback: crate::domains::ui::playback_ui::ordinary::Controller,
    pub background:
        crate::domains::settings::sections::theme::background::Background,
    /// Opt-in development fixture session; absent in ordinary player startup.
    pub design_preview:
        Option<crate::infra::design_preview::DesignPreviewState>,
    /// Domain registry containing all domain-specific state
    pub domains: DomainRegistry,

    /// Central focus manager for coordinating keyboard traversal
    pub focus: FocusManager,

    /// Tab manager for independent tab states
    pub tab_manager: TabManager,

    /// Server URL - needed by multiple domains
    pub server_url: String,
    /// Persistable URL or connection descriptor; never the local bridge.
    pub selected_endpoint: String,
    pub direct_connection: Option<Arc<ferrex_connect::NativeConnection>>,
    pub direct_connection_error: Option<String>,
    /// A route rebuilt after logout must not restore a session, even if a
    /// storage failure left an old record behind.
    pub skip_stored_session: bool,

    /// Shared services and infra
    pub api_service: Arc<dyn ApiService>,
    pub image_service: Arc<UnifiedImageService>,
    pub disk_image_cache: Option<Arc<PlayerDiskImageCache>>,
    pub disk_media_repo_cache: Option<Arc<PlayerDiskMediaRepoCache>>,
    pub scan_monitor: crate::domains::library::update_handlers::scan_monitor::ScanMonitorState,
    /// The connection lifecycle's verified receipt, while access may be used.
    pub content_access: Option<ferrex_player_api::content_access::ContentAccessReceipt>,
    pub image_receiver: ImageWakeReceiver,
    /// Top-level application state
    pub loading: bool,
    pub is_authenticated: bool,
    pub window_size: iced::Size,
    pub window_position: Option<iced::Point>,
    pub is_fullscreen: bool,

    /// Secondary windows
    pub search_window_id: Option<iced::window::Id>,

    /// Window management
    pub windows: WindowManager,

    /// MediaRepo for new architecture - single source of truth for media/library data
    pub media_repo: Arc<StdRwLock<Option<MediaRepo>>>,

    /// Runtime configuration for user-adjustable performance/animation settings
    pub runtime_config: RuntimeConfig,

    /// Selected top-level interface mode. Desktop is the default; 10-foot is opt-in.
    pub interface_mode: InterfaceMode,
}

impl State {
    pub fn connection_label(&self) -> String {
        if let Ok(ferrex_player_api::ServerProfile::Direct { descriptor }) =
            ferrex_player_api::ServerProfile::parse(&self.selected_endpoint)
        {
            format!("Direct server {}", descriptor.server_id)
        } else {
            self.server_url.clone()
        }
    }

    pub fn connection_problem(&self) -> Option<&str> {
        self.direct_connection_error.as_deref().or_else(|| {
            self.direct_connection.as_ref().and_then(|connection| match connection.status() {
                ferrex_connect::BridgeStatus::IdentityMismatch => Some(
                    "The server identity has changed. Ask its owner for a fresh connection link.",
                ),
                ferrex_connect::BridgeStatus::NoDirectRoute => Some(
                    "No direct route to the server from this network. Try another network, or ask the server owner about a port forward.",
                ),
                _ => None,
            })
        })
    }

    /// Explicit isolated storage override; ordinary construction uses platform storage.
    pub fn configure_companion_receiver(&mut self, root: std::path::PathBuf) {
        if self.playback_runtime.operations.is_none() {
            self.playback_runtime.operations = Some(
                crate::domains::companion_receiver::shell::Coordinator::new(
                    self.companion_api.clone(),
                    root,
                ),
            );
        }
    }

    /// Create a new State with the given server URL
    pub fn new(server_url: String) -> Self {
        Self::new_with_interface_mode(server_url, InterfaceMode::Desktop)
    }

    /// Create a new State with an explicit interface mode.
    pub fn new_with_interface_mode(
        server_url: String,
        interface_mode: InterfaceMode,
    ) -> Self {
        let selected_endpoint = ApiClient::normalize_profile(&server_url)
            .unwrap_or_else(|_| server_url.trim().to_owned());
        let profile =
            ferrex_player_api::ServerProfile::parse(&selected_endpoint);
        let server_url = profile
            .as_ref()
            .ok()
            .and_then(|p| p.identity_key().ok())
            .unwrap_or_default();
        let mut direct_connection = None;
        let mut direct_connection_error = None;
        let api_client = match profile {
            Ok(
                ref profile @ ferrex_player_api::ServerProfile::Direct {
                    ref descriptor,
                },
            ) => {
                match ferrex_connect::NativeConnection::start(
                    descriptor.clone(),
                ) {
                    Ok(connection) => {
                        let client = ApiClient::for_profile(
                            profile,
                            connection.base_url().into(),
                        )
                        .expect("connector supplies a valid loopback route");
                        direct_connection = Some(Arc::new(connection));
                        client
                    }
                    Err(_) => {
                        direct_connection_error = Some("Could not start direct access. Choose the connection again to retry.".into());
                        let client = ApiClient::for_profile(
                            profile,
                            format!(
                                "http://127.0.0.1:0/__ferrex_connect/{}",
                                "_".repeat(43)
                            ),
                        )
                        .expect("valid unavailable route");
                        client.retire_endpoint();
                        client
                    }
                }
            }
            Ok(ferrex_player_api::ServerProfile::Http { url }) => {
                ApiClient::new(url)
            }
            Err(error) => {
                direct_connection_error = Some(error.to_string());
                let client = ApiClient::new("http://127.0.0.1:0".into());
                client.retire_endpoint();
                client
            }
        };

        // Create shared resources
        // Initialize MediaRepo (will be populated when libraries are loaded)
        let media_repo = Arc::new(StdRwLock::new(None));
        let ui_accessor: Accessor<ReadOnly> = Accessor::new(media_repo.clone());
        let search_accessor: Accessor<ReadOnly> =
            Accessor::new(media_repo.clone());
        let lib_accessor: Accessor<ReadWrite> =
            Accessor::new(media_repo.clone());
        // Media and library domains should be combined
        let media_accessor: Accessor<ReadWrite> =
            Accessor::new(media_repo.clone());

        // Generate the poster SDF font atlas off the UI thread so the first
        // frame containing a poster does not pay for it (process-global).
        crate::infra::shader_widgets::poster::font_atlas::prewarm_shared_font_atlas();

        let (image_service, receiver) =
            UnifiedImageService::for_route(direct_connection.is_some());
        let image_service_arc = Arc::new(image_service);

        let disk_image_cache = match PlayerDiskImageCache::try_new_for_server(
            &server_url,
            PlayerDiskImageCacheLimits::defaults(),
        ) {
            Ok(cache) => {
                let cache = Arc::new(cache);
                // The first index walk and evictions run on the runtime, not
                // before the first frame. Every construction (startup and
                // endpoint replacement) goes through this State factory.
                cache.spawn_initial_cleanup();
                Some(cache)
            }
            Err(e) => {
                log::warn!(
                    "Failed to initialize disk image cache; continuing without it: {e}"
                );
                None
            }
        };

        let disk_media_repo_cache =
            match PlayerDiskMediaRepoCache::try_new_for_server(&server_url) {
                Ok(cache) => Some(Arc::new(cache)),
                Err(e) => {
                    log::warn!(
                        "Failed to initialize media repo disk cache; continuing without it: {e}"
                    );
                    None
                }
            };

        // Create service builder/toggles first (used by multiple domains)
        let service_builder = ServiceBuilder::new();

        // RUS-136: Create single ApiClientAdapter instance to share across all domains
        let api_adapter =
            Arc::new(ApiClientAdapter::new(Arc::new(api_client.clone())));
        let api_service: Arc<dyn ApiService> = api_adapter.clone();

        // RUS-136: Create trait-based AuthService via adapter
        // Create AuthManager inline for the adapter (not stored in State)
        let auth_manager = AuthManager::new(api_client.clone());
        let mgr_arc = std::sync::Arc::new(auth_manager);
        let adapter = AuthManagerAdapter::new(mgr_arc);
        let auth_service = std::sync::Arc::new(adapter);

        // Create domain states with required services
        let auth_state =
            AuthDomainState::new(api_service.clone(), auth_service.clone());

        let library_state =
            LibraryDomainState::new(Some(api_service.clone()), lib_accessor);

        let media_state =
            MediaDomainState::new(media_accessor, Some(api_service.clone()));

        let metadata_state = MetadataDomainState::new(
            server_url.clone(),
            Some(api_service.clone()),
            image_service_arc.clone(),
        );

        let ui_state = UIDomainState {
            library_surfaces: Default::default(),
            home_rows: Default::default(),
            channels: Default::default(),
            bulk_watch: Default::default(),
            artwork: Default::default(),
            collection_save: Default::default(),
            exploration: Default::default(),
            search_sessions: Default::default(),
            view: crate::domains::ui::types::ViewState::Library,
            repo_accessor: ui_accessor.clone(),
            // New zero-copy fields
            movie_yoke_cache: YokeCache::new(2048),
            series_yoke_cache: YokeCache::new(256),
            season_yoke_cache: YokeCache::new(512),
            episode_yoke_cache: YokeCache::new(2048),

            movies_carousel: CarouselState::new(0),
            tv_carousel: CarouselState::new(0),

            scope: Scope::Home,
            sort_by: SortBy::Title,
            sort_order: SortOrder::Ascending,
            loading: false,
            error_message: None,
            window_size: iced::Size::new(1280.0, 720.0),

            // UI scaling - start with default context (all scales at 1.0)
            scaling_context: ScalingContext::default(),
            size_provider: SizeProvider::default(),
            scaled_layout: ScaledLayout::default(),
            scale_slider_preview: None,
            scale_text_input: String::from("1.0"),

            expanded_shows: HashSet::new(),
            hovered_media_id: None,
            theme_color_cache: RwLock::new(HashMap::new()),
            current_library_id: None,
            last_prefetch_tick: None,
            scroll_manager: ScrollPositionManager::default(),
            background_shader_state: BackgroundShaderState::default(),
            show_library_menu: false,
            library_menu_target: None,
            is_fullscreen: false,
            show_filter_panel: false,
            selected_content_ratings: Vec::new(),
            selected_genres: Vec::new(),
            selected_decade: None,
            selected_resolution: UiResolution::Any,
            selected_watch_status: UiWatchStatus::Any,
            show_seasons_carousel: None,
            season_episodes_carousel: None,
            library_maintenance_confirmation: None,
            library_maintenance_in_flight: None,
            navigation: Default::default(),
            detail_pages: Default::default(),
            play_intent: Default::default(),
            watch_status_unavailable: false,
            poster_anim_active_until: None,
            motion_controller: MotionController::new(),
            carousel_registry: CarouselRegistry::new(),
            carousel_focus: CarouselFocus::new(),
            poster_menu_open: None,
            poster_menu_states: HashMap::new(),
            toast_manager: crate::domains::ui::feedback_ui::ToastManager::new(),
            tenfoot_home:
                crate::domains::ui::views::tenfoot::home::TenFootHomeState::new(
                ),
            tenfoot_shell: Default::default(),
            tenfoot_library: Default::default(),
            tenfoot_detail:
                crate::domains::ui::views::tenfoot::detail::TenFootDetailState::new(
                ),
            #[cfg(feature = "debug-cache-overlay")]
            cache_overlay_sample: None,
        };

        // Create settings service adapter
        let api_arc = Arc::new(api_client.clone());
        let settings_adapter = SettingsApiAdapter::new(api_arc);
        let settings_service = Arc::new(settings_adapter);

        let settings_state = SettingsDomainState::new(
            auth_service.clone(),
            api_service.clone(),
            settings_service,
        );

        #[cfg(feature = "unimplemented")]
        let streaming_state = {
            // Create streaming service adapter
            let api_arc_stream = Arc::new(api_client.clone());
            let streaming_adapter = StreamingApiAdapter::new(api_arc_stream);
            let streaming_service = Arc::new(streaming_adapter);
            StreamingDomainState::new(
                api_service.clone(),
                streaming_service,
                ui_accessor.clone(),
            )
        };

        let mut user_mgmt_state = UserManagementDomainState {
            api_service: Some(api_service.clone()),
            user_admin_service: None,
            ..Default::default()
        };

        if service_builder.toggles().prefer_trait_services {
            let api_arc = std::sync::Arc::new(api_client.clone());
            let adapter = UserAdminApiAdapter::new(api_arc);
            user_mgmt_state.user_admin_service =
                Some(std::sync::Arc::new(adapter));
        }

        let player_domain = PlayerDomain::new(Some(api_service.clone()));

        let search_domain = SearchDomain::new_with_metrics(
            Some(api_service.clone()),
            Some(Arc::new(search_accessor)),
        );

        // Create domain registry
        let domains = DomainRegistry {
            auth: crate::domains::auth::AuthDomain::new(auth_state),
            library: crate::domains::library::LibraryDomain::new(library_state),
            media: crate::domains::media::MediaDomain::new(media_state),
            metadata: crate::domains::metadata::MetadataDomain::new(
                metadata_state,
            ),
            player: player_domain,
            ui: crate::domains::ui::UIDomain::new(ui_state),
            settings: crate::domains::settings::SettingsDomain::new(
                settings_state,
            ),

            #[cfg(feature = "unimplemented")]
            streaming: crate::domains::streaming::StreamingDomain::new(
                streaming_state,
            ),
            user_management:
                crate::domains::user_management::UserManagementDomain::new(
                    user_mgmt_state,
                ),
            search: search_domain,
        };

        // Create tab manager (NEW ARCHITECTURE)
        let mut tab_manager = TabManager::new(ui_accessor.clone());
        // Initialize and activate the All tab at startup
        tab_manager.get_or_create_tab(crate::domains::ui::tabs::TabId::Home);
        tab_manager.set_active_tab(crate::domains::ui::tabs::TabId::Home);
        tab_manager.refresh_active_tab();
        log::info!(
            "[Startup] Initialized and activated All tab for curated view"
        );

        // NOTE: Tabs and views use the repo accessor pattern for data access
        log::info!(
            "[Architecture] TabManager created for independent tab state management"
        );

        let mut state = Self {
            app_quit: None,
            endpoint: Default::default(),
            connection: Default::default(),
            companion_api: api_client.clone(),
            remote: Default::default(),
            live_target: crate::live_target::Dormant::new(api_client.clone()),
            playback_runtime: crate::playback_runtime::Runtime::new(
                api_client.clone(),
            ),
            background: Default::default(),
            domains,
            focus: FocusManager::default(),
            tab_manager,
            server_url: server_url.clone(),
            selected_endpoint,
            direct_connection,
            direct_connection_error,
            skip_stored_session: false,
            api_service,
            image_service: image_service_arc.clone(), // TODO: Fix this clone
            disk_image_cache,
            disk_media_repo_cache,
            scan_monitor: Default::default(),
            content_access: None,
            image_receiver: Arc::new(tokio::sync::Mutex::new(receiver)),
            loading: true,
            is_authenticated: false,
            window_size: iced::Size::new(1280.0, 720.0),
            window_position: None,
            is_fullscreen: false,
            search_window_id: None,
            windows: WindowManager::new(),
            media_repo,
            runtime_config: RuntimeConfig::new(),
            interface_mode,
            design_preview: None,
            catalog: Default::default(),
            ordinary_playback: Default::default(),
        };
        crate::domains::settings::persistence::restore(&mut state);
        state
    }

    /// Helper method to access UI state (commonly accessed)
    pub fn view_state(&self) -> &crate::domains::ui::types::ViewState {
        &self.domains.ui.state.view
    }

    /// Helper method to check authentication
    pub fn is_authenticated(&self) -> bool {
        self.domains.auth.state.is_authenticated
    }

    /// Helper method to get current library ID
    pub fn current_library_id(&self) -> Option<LibraryId> {
        self.domains.ui.state.scope.lib_id()
    }

    /// Update TabManager with library information
    pub fn update_tab_manager_libraries(&mut self) {
        self.tab_manager
            .set_libraries(&self.domains.library.state.libraries);
    }

    /// Get the active tab ID
    pub fn active_tab_id(&self) -> TabId {
        self.tab_manager.active_tab_id()
    }
}

impl Default for State {
    fn default() -> Self {
        Self::new("http://localhost:8000".to_string())
    }
}
