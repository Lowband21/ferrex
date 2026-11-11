use std::sync::Arc;

pub mod endpoint;

use iced::Task;
use uuid::Uuid;

use crate::common::messages::DomainMessage;
use crate::domains::auth::{
    messages as auth_messages, types::AuthenticationFlow,
};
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
        // Prefer http by default during local development to avoid TLS surprises.
        // Rationale: release builds do not accept self-signed TLS; http avoids connection failures.
        let raw = std::env::var("FERREX_SERVER_URL")
            .ok()
            .or_else(|| {
                crate::domains::auth::storage::AuthStorage::new()
                    .ok()
                    .and_then(|store| {
                        store.load_selected_endpoint().ok().flatten()
                    })
            })
            .unwrap_or_else(|| "http://localhost:3000".to_string());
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

fn sanitize_server_url(input: &str) -> String {
    crate::infra::ApiClient::normalize_endpoint(input)
        .unwrap_or_else(|_| "http://localhost:3000".to_owned())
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

    // Pending collection saves survive a restart (S8); isolated runs keep none.
    if !config.use_test_stubs() {
        state.domains.ui.state.collection_save.use_default_store();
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

    #[cfg(feature = "unimplemented")]
    {
        state.domains.streaming.state.api_service = api_stub.clone();
    }

    state.domains.user_management.state.api_service = Some(api_stub.clone());
    // The typed admin adapter is a separate transport from api_service. Until
    // admin fixtures have their own implementation, fail locally, never fall
    // through to the real adapter constructed by State::new.
    state.domains.user_management.state.user_admin_service = None;
    state.domains.player.api_service = Some(api_stub.clone());

    state.domains.search =
        SearchDomain::new_with_metrics(Some(api_stub.clone()), None);
}

/// Run the ordinary stored-auth/login bootstrap for the current factory bundle.
pub(super) fn authentication_task(state: &State) -> Task<DomainMessage> {
    let auth_service = state.domains.auth.state.auth_service.clone();

    let auth_task = Task::perform(
        async move {
            log::info!("[Auth] Checking for stored authentication...");

            match auth_service.load_from_keychain().await {
                Ok(Some(stored_auth)) => {
                    log::info!(
                        "[Auth] Found stored auth for user: {}",
                        stored_auth.user.username
                    );

                    let auto_login_enabled = auth_service
                        .is_auto_login_enabled(&stored_auth.user.id)
                        .await
                        .unwrap_or(false)
                        && stored_auth.user.preferences.auto_login_enabled;

                    log::info!(
                        "[Auth] Auto-login enabled: {}",
                        auto_login_enabled
                    );

                    if auto_login_enabled {
                        match auth_service.apply_stored_auth(stored_auth).await
                        {
                            Ok(()) => {
                                log::info!("[Auth] Auto-login successful");
                                Ok::<Option<bool>, String>(Some(true))
                            }
                            Err(e) => {
                                log::error!(
                                    "[Auth] Failed to apply stored auth: {}",
                                    e
                                );
                                Err::<Option<bool>, String>(e.to_string())
                            }
                        }
                    } else {
                        log::info!("[Auth] Auto-login disabled");
                        Ok::<Option<bool>, String>(Some(false))
                    }
                }
                Ok(None) => {
                    log::info!("[Auth] No stored auth found");
                    Ok::<Option<bool>, String>(None)
                }
                Err(e) => {
                    log::error!("[Auth] Error loading stored auth: {}", e);
                    Err::<Option<bool>, String>(e.to_string())
                }
            }
        },
        authentication_result,
    );

    auth_task
}

fn authentication_result(
    result: Result<Option<bool>, String>,
) -> DomainMessage {
    match result {
        Ok(Some(true)) => {
            log::info!("[Auth] Auto-login enabled, sending CheckAuthStatus");
            DomainMessage::Auth(auth_messages::AuthMessage::CheckAuthStatus)
        }
        Ok(Some(false)) | Ok(None) => {
            log::info!(
                "[Auth] Auto-login disabled or no stored auth, sending LoadUsers"
            );
            DomainMessage::Auth(auth_messages::AuthMessage::LoadUsers)
        }
        Err(e) => {
            log::error!("[Auth] Error during auth check: {}", e);
            DomainMessage::Auth(auth_messages::AuthMessage::AutoLoginFailed(e))
        }
    }
}

/// Boot logic for the running application, returning the initial state and task batch.
pub fn runtime_boot(config: &AppConfig) -> (State, Task<DomainMessage>) {
    let state = base_state(config);

    let auth_task = authentication_task(&state);

    #[cfg(feature = "demo")]
    let tasks = {
        if config.demo_mode {
            // In demo mode, prefer stored auth when available and permitted, else
            // fall back to authenticating with the configured demo credentials.
            let auth_service = state.domains.auth.state.auth_service.clone();
            let (username, password) = config.demo_credentials.clone();
            vec![Task::perform(
                async move {
                    log::info!(
                        "[Demo] Demo mode boot: checking stored auth first"
                    );
                    match auth_service.load_from_keychain().await {
                        Ok(Some(stored_auth)) => {
                            let enabled = auth_service
                                .is_auto_login_enabled(&stored_auth.user.id)
                                .await
                                .unwrap_or(false)
                                && stored_auth
                                    .user
                                    .preferences
                                    .auto_login_enabled;
                            if enabled {
                                match auth_service
                                    .apply_stored_auth(stored_auth)
                                    .await
                                {
                                    Ok(()) => {
                                        log::info!(
                                            "[Demo] Applied stored auth; proceeding to CheckAuthStatus"
                                        );
                                        DomainMessage::Auth(
                                            auth_messages::AuthMessage::CheckAuthStatus,
                                        )
                                    }
                                    Err(e) => {
                                        log::warn!(
                                            "[Demo] Failed to apply stored auth: {} — trying demo credentials",
                                            e
                                        );
                                        let result = auth_service
                                            .authenticate_device(
                                                username.to_string(),
                                                password.to_string(),
                                                true,
                                            )
                                            .await
                                            .map_err(|err| err.to_string());
                                        DomainMessage::Auth(
                                            auth_messages::AuthMessage::AuthResult(
                                                result,
                                            ),
                                        )
                                    }
                                }
                            } else {
                                log::info!(
                                    "[Demo] Auto-login disabled; authenticating demo user"
                                );
                                let result = auth_service
                                    .authenticate_device(
                                        username.to_string(),
                                        password.to_string(),
                                        true,
                                    )
                                    .await
                                    .map_err(|err| err.to_string());
                                DomainMessage::Auth(
                                    auth_messages::AuthMessage::AuthResult(
                                        result,
                                    ),
                                )
                            }
                        }
                        Ok(None) | Err(_) => {
                            log::info!(
                                "[Demo] No valid stored auth; authenticating demo user"
                            );
                            let result = auth_service
                                .authenticate_device(
                                    username.to_string(),
                                    password.to_string(),
                                    true,
                                )
                                .await
                                .map_err(|err| err.to_string());
                            DomainMessage::Auth(
                                auth_messages::AuthMessage::AuthResult(result),
                            )
                        }
                    }
                },
                |msg| msg,
            )]
        } else {
            vec![auth_task]
        }
    };

    #[cfg(not(feature = "demo"))]
    let tasks = vec![auth_task];

    let generation = state.endpoint.generation;
    (
        state,
        ferrex_player_ui::endpoint::fence(Task::batch(tasks), generation),
    )
}

/// Utility helper for presets to reset authentication state.
pub fn reset_to_first_run(state: &mut State) {
    state.is_authenticated = false;
    state.domains.auth.state.is_authenticated = false;
    state.domains.auth.state.user_permissions = None;
    state.domains.auth.state.auth_flow = AuthenticationFlow::CheckingSetup;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_auth_transport_failure_routes_to_retry_instead_of_user_loading() {
        assert!(matches!(
            authentication_result(Err("transport unavailable".into())),
            DomainMessage::Auth(auth_messages::AuthMessage::AutoLoginFailed(_))
        ));
        assert!(matches!(
            authentication_result(Ok(Some(true))),
            DomainMessage::Auth(auth_messages::AuthMessage::CheckAuthStatus)
        ));
        for absent_or_disabled in [None, Some(false)] {
            assert!(matches!(
                authentication_result(Ok(absent_or_disabled)),
                DomainMessage::Auth(auth_messages::AuthMessage::LoadUsers)
            ));
        }
    }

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
    fn tenfoot_truthy_values_are_recognized() {
        for value in ["1", "true", "TRUE", " yes ", "on"] {
            assert!(matches_truthy(value), "{value:?} should be truthy");
        }

        for value in ["", "0", "false", "off", "no", "enabled"] {
            assert!(!matches_truthy(value), "{value:?} should not be truthy");
        }
    }
}
