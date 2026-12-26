use std::sync::Arc;

pub mod endpoint;

use iced::Task;
use uuid::Uuid;

use crate::common::messages::DomainMessage;
use crate::domains::auth::{storage::AuthStorage, types::AuthenticationFlow};
use crate::infra::service_registry::init_registry;
use crate::state::{InterfaceMode, State};

#[derive(Clone, Debug)]
pub struct AppConfig {
    pub background_store: Option<std::path::PathBuf>,
    pub design_preview: Option<crate::design_preview::DesignPreviewConfig>,
    pub server_url: Arc<str>,
    pub use_test_stubs: bool,
    pub tenfoot_mode: bool,
    #[cfg(feature = "demo")]
    pub demo_mode: bool,
    #[cfg(feature = "demo")]
    pub demo_credentials: (Arc<str>, Arc<str>),
}

impl AppConfig {
    pub fn new(server_url: impl Into<String>) -> Self {
        let server_url = sanitize_server_url(&server_url.into());
        Self {
            background_store: None,
            design_preview: None,
            server_url: Arc::from(server_url),
            use_test_stubs: false,
            tenfoot_mode: false,
            #[cfg(feature = "demo")]
            demo_mode: false,
            #[cfg(feature = "demo")]
            demo_credentials: (Arc::from("demo"), Arc::from("demodemo")),
        }
    }

    pub fn from_environment() -> Self {
        let store = AuthStorage::new().ok();
        let raw = first_server(given_address(), store.as_ref());
        let server_url = sanitize_server_url(&raw);
        let tenfoot_mode = tenfoot_mode_requested();

        #[cfg(feature = "demo")]
        {
            let env_value = std::env::var("FERREX_PLAYER_DEMO_MODE")
                .or_else(|_| std::env::var("FERREX_DEMO_MODE"))
                .unwrap_or_default();
            let demo_mode = matches!(
                env_value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes"
            ) || std::env::args().any(|arg| arg == "--demo");

            let demo_credentials = (
                Arc::from(
                    std::env::var("FERREX_DEMO_USERNAME")
                        .ok()
                        .map(|value| value.trim().to_string())
                        .filter(|value| !value.is_empty())
                        .unwrap_or_else(|| "demo".into()),
                ),
                Arc::from(
                    std::env::var("FERREX_DEMO_PASSWORD")
                        .ok()
                        .map(|value| value.trim().to_string())
                        .filter(|value| !value.is_empty())
                        .unwrap_or_else(|| "demodemo".into()),
                ),
            );

            Self {
                background_store: None,
                design_preview: None,
                server_url: Arc::from(server_url),
                use_test_stubs: false,
                tenfoot_mode,
                demo_mode,
                demo_credentials,
            }
        }

        #[cfg(not(feature = "demo"))]
        {
            Self {
                background_store: None,
                design_preview: None,
                server_url: Arc::from(server_url),
                use_test_stubs: false,
                tenfoot_mode,
            }
        }
    }

    pub fn server_url(&self) -> &str {
        &self.server_url
    }

    pub fn use_test_stubs(&self) -> bool {
        self.use_test_stubs
    }

    pub fn tenfoot_enabled(&self) -> bool {
        self.tenfoot_mode
    }

    pub fn interface_mode(&self) -> InterfaceMode {
        if self.tenfoot_mode {
            InterfaceMode::TenFoot
        } else {
            InterfaceMode::Desktop
        }
    }

    pub fn with_background_store(mut self, path: std::path::PathBuf) -> Self {
        self.background_store = Some(path);
        self
    }

    pub fn with_test_stubs(mut self, enabled: bool) -> Self {
        self.use_test_stubs = enabled;
        self
    }

    pub fn with_tenfoot_mode(mut self, enabled: bool) -> Self {
        self.tenfoot_mode = enabled;
        self
    }
}

/// The server that this computer is set up for, such as by NixOS.
fn given_address() -> Option<String> {
    let given = std::env::var("FERREX_SERVER_URL").ok();
    given.filter(|address| !address.trim().is_empty())
}

/// The server to start with. One that was chosen in the player goes before
/// the one that the computer is set up for.
fn first_server(given: Option<String>, store: Option<&AuthStorage>) -> String {
    let chosen = |store: &AuthStorage| {
        store
            .load_selected_endpoint(given.as_deref())
            .ok()
            .flatten()
    };
    // Prefer http by default during local development to avoid TLS surprises.
    // Rationale: release builds do not accept self-signed TLS; http avoids connection failures.
    store
        .and_then(chosen)
        .or(given)
        .unwrap_or_else(|| "http://localhost:3000".to_string())
}

fn sanitize_server_url(input: &str) -> String {
    crate::infra::ApiClient::normalize_profile(input)
        .unwrap_or_else(|_| input.trim().to_owned())
}

fn tenfoot_mode_requested() -> bool {
    #[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
    let platform_default = super::steamos_identity::gaming_mode();
    #[cfg(not(all(feature = "mpv-vulkan-composited", target_os = "linux")))]
    let platform_default = false;
    let env_enabled = std::env::var("FERREX_10FT")
        .ok()
        .map(|value| matches_truthy(&value))
        .unwrap_or(platform_default);

    env_enabled || std::env::args().any(|arg| arg == "--10ft")
}

fn matches_truthy(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Boot logic used both by the runtime application and presets.
pub fn base_state(config: &AppConfig) -> State {
    let mut state = State::new_with_interface_mode(
        config.server_url().to_string(),
        config.interface_mode(),
    );

    if let Some(path) = config.background_store.clone().or_else(|| {
        if config.use_test_stubs() {
            None
        } else {
            crate::infra::background::default_store_path()
        }
    }) {
        state.background.start(path);
    }

    // Pending collection saves and the lease requirement survive a restart
    // (S8, I5); isolated runs keep none.
    if !config.use_test_stubs() {
        state.domains.ui.state.collection_save.use_default_store();
        state.connection.use_default_store();
    }

    init_registry(state.image_service.clone());

    let lib_id: Option<Uuid> =
        state.domains.ui.state.scope.lib_id().map(|id| id.to_uuid());

    state
        .domains
        .ui
        .state
        .background_shader_state
        .update_depth_lines(
            &state.domains.ui.state.view,
            state.window_size.width,
            state.window_size.height,
            lib_id,
        );

    if config.use_test_stubs() {
        apply_test_stubs(&mut state);
    }

    state
}

// The screenshot CLI is available without iced_tester. Never silently retain
// real auth/API services when a preset explicitly requests service isolation.
fn apply_test_stubs(state: &mut State) {
    use crate::domains::search::SearchDomain;
    use crate::infra::preset_stubs::{
        StubAuthService, TestApiService, TestSettingsService,
    };
    use crate::infra::services::auth::AuthService;
    use crate::infra::services::settings::SettingsService;

    let api_stub: Arc<TestApiService> =
        Arc::new(TestApiService::new(state.server_url.clone()));
    let auth_stub: Arc<StubAuthService> = Arc::new(StubAuthService::new());
    let settings_stub: Arc<TestSettingsService> =
        Arc::new(TestSettingsService::with_default_device());

    let auth_service: Arc<dyn AuthService> = auth_stub.clone();
    let settings_service: Arc<dyn SettingsService> = settings_stub.clone();

    state.api_service = api_stub.clone();
    // Interactive fixture settings must never clear or persist a real user's
    // per-server caches. These options also fence the image-loading adapter.
    state.disk_image_cache = None;
    state.disk_media_repo_cache = None;

    state.domains.auth.state.api_service = api_stub.clone();
    state.domains.auth.state.auth_service = auth_service.clone();

    state.domains.settings.auth_service = auth_service;
    state.domains.settings.api_service = api_stub.clone();
    state.domains.settings.settings_service = settings_service;

    let stub_devices = settings_stub.devices();
    state.domains.settings.device_management_state.devices = stub_devices
        .iter()
        .map(|device| {
            crate::domains::settings::sections::devices::state::UserDevice {
                device_id: device.id.to_string(),
                device_name: device.name.clone(),
                device_type: format!("{:?}", device.platform),
                last_active: device.last_activity,
                is_current_device: false,
                location: device
                    .metadata
                    .get("location")
                    .and_then(|value| value.as_str())
                    .map(|s| s.to_string()),
            }
        })
        .collect();

    api_stub.set_devices(stub_devices);

    state.domains.library.state.api_service = Some(api_stub.clone());
    state.domains.media.state.api_service = Some(api_stub.clone());
    state.domains.metadata.state.api_service = Some(api_stub.clone());

    state.domains.user_management.state.api_service = Some(api_stub.clone());
    // The typed admin adapter is a separate transport from api_service. Until
    // admin fixtures have their own implementation, fail locally, never fall
    // through to the real adapter constructed by State::new.
    state.domains.user_management.state.user_admin_service = None;
    state.domains.player.api_service = Some(api_stub.clone());

    state.domains.search =
        SearchDomain::new_with_metrics(Some(api_stub.clone()), None);
}

/// Boot logic for the running application, returning the initial state and task batch.
pub fn runtime_boot(config: &AppConfig) -> (State, Task<DomainMessage>) {
    let mut state = base_state(config);

    // In demo mode, prefer stored auth when available and permitted, else
    // fall back to authenticating with the configured demo credentials:
    // the host signs the demo account in once the lifecycle has found no
    // session to restore, so it knows the server the sign-in names.
    #[cfg(feature = "demo")]
    if config.demo_mode {
        let (username, password) = config.demo_credentials.clone();
        state.connection.automatic_login =
            Some(ferrex_player_ui::connection::AutomaticLogin {
                username: username.to_string(),
                password: password.to_string(),
            });
    }

    // The connection lifecycle reads the stored session, restores it and
    // verifies access; with none, it shows the login flow (D6).
    let auth_task = ferrex_player_ui::connection::start(&mut state);

    let epoch = state.connection.epoch();
    (state, ferrex_player_ui::endpoint::fence(auth_task, epoch))
}

/// Utility helper for presets to reset authentication state.
pub fn reset_to_first_run(state: &mut State) {
    state.is_authenticated = false;
    state.domains.auth.state.is_authenticated = false;
    state.domains.auth.state.user_permissions = None;
    state.domains.auth.state.auth_flow = AuthenticationFlow::LoadingUsers;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_config_defaults_to_desktop_mode() {
        let config = AppConfig::new("localhost:3000");

        assert!(!config.tenfoot_enabled());
        assert_eq!(config.interface_mode(), InterfaceMode::Desktop);
    }

    #[test]
    fn app_config_can_select_tenfoot_mode() {
        let config = AppConfig::new("localhost:3000").with_tenfoot_mode(true);

        assert!(config.tenfoot_enabled());
        assert_eq!(config.interface_mode(), InterfaceMode::TenFoot);
    }

    #[test]
    fn chosen_server_goes_before_the_one_of_the_computer() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("auth_cache.enc");
        let store = AuthStorage::with_cache_path(path);
        let first = |given: Option<&str>| {
            first_server(given.map(Into::into), Some(&store))
        };
        assert_eq!(first(None), "http://localhost:3000");
        let given = Some("https://home.test");
        assert_eq!(first(given), "https://home.test");
        let chosen = "https://chosen.test";
        store.save_selected_endpoint(chosen, given).unwrap();
        assert_eq!(first(given), chosen);
        assert_eq!(first(None), chosen);
        assert_eq!(first(Some("https://moved.test")), "https://moved.test");
        assert_eq!(
            first_server(given.map(Into::into), None),
            "https://home.test"
        );
    }

    #[test]
    fn tenfoot_truthy_values_are_recognized() {
        for value in ["1", "true", "TRUE", " yes ", "on"] {
            assert!(matches_truthy(value), "{value:?} should be truthy");
        }

        for value in ["", "0", "false", "off", "no", "enabled"] {
            assert!(!matches_truthy(value), "{value:?} should not be truthy");
        }
    }
}
