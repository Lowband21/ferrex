use std::{collections::HashMap, fmt, sync::Arc};

use anyhow::anyhow;
use chrono::{DateTime, Duration, Utc};
use tokio::sync::Mutex;
use tracing::info;
use uuid::Uuid;

use crate::application::auth::AuthApplicationFacade;
use crate::infra::app_context::AppContext;
use crate::infra::cache::{MovieBatchesCache, SeriesBundlesCache};
use crate::infra::config::{Config, store::Store};
use crate::infra::playback::{inspector::Inspector, service::Playbacks};
use crate::infra::scan::scan_manager::ScanControlPlane;
use crate::infra::setup_code::SetupCode;
use crate::infra::thumbnail_service::ThumbnailService;
use crate::infra::websocket::ConnectionManager;
use crate::infra::{
    backup::Backups, connections::Connections, folders::Folders, keep::Keeper,
    machine::Machine, needs::Needs, origins::Origins, regular::Regular,
    shares::Shares,
};
use ferrex_core::application::{
    intelligence_runtime::IntelligenceRunManager, unit_of_work::AppUnitOfWork,
};
use ferrex_core::database::PostgresDatabase;
use ferrex_core::database::repository_ports::setup_claims::SetupClaimsRepository;
use ferrex_core::domain::setup::SetupClaimService;
use ferrex_core::domain::users::auth::{
    AuthCrypto,
    domain::{
        services::{
            AuthenticationService, DeviceTrustService, PinManagementService,
        },
        value_objects::SessionScope,
    },
};
use ferrex_core::infra::media::{
    image_service::ImageService, providers::TmdbApiProvider,
};
use ferrex_settings::Settings;
use ferrex_transcode::{hardware::Routes, tools::Tools};

#[cfg(feature = "demo")]
use crate::demo::DemoCoordinator;

#[derive(Clone)]
pub struct AppState {
    pub(crate) broadcast: Arc<crate::infra::broadcast::Host>,
    inspector: Arc<Inspector>,
    playbacks: Arc<Playbacks>,
    pub(crate) music_audio: crate::handlers::catalog::audio::Conversions,
    context: Arc<AppContext>,
    pub(crate) media_connections:
        ferrex_core::database::repositories::connections::ConnectionRepository,
    pub(crate) discovery_model_settings_lock: Arc<Mutex<()>>,
    discovery_runtime: Option<Arc<IntelligenceRunManager>>,
    local_discovery_runtime: Option<Arc<IntelligenceRunManager>>,
    setup_code: SetupCode,
    pub(crate) oidc: crate::handlers::users::auth::oidc::OpenId,
    metadata_provider: Arc<TmdbApiProvider>,
    settings: Arc<Store>,
    connections: Connections,
    origins: Origins,
    shares: Shares,
    needs: Needs,
    folders: Folders,
    machine: Machine,
    backups: Backups,
    keeper: Option<Keeper>,
    regular: Regular,
    started_at: DateTime<Utc>,
    /// Track admin sessions per device for PIN authentication eligibility
    pub admin_sessions: Arc<Mutex<HashMap<Uuid, AdminSessionInfo>>>,
    pub series_bundles_cache: Arc<SeriesBundlesCache>,
    pub movie_batches_cache: Arc<MovieBatchesCache>,
}

impl fmt::Debug for AppState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppState").finish_non_exhaustive()
    }
}

#[derive(Debug, Clone)]
pub struct AdminSessionInfo {
    pub user_id: Uuid,
    pub device_id: Uuid,
    pub authenticated_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub session_token: String,
}

impl AdminSessionInfo {
    pub fn new(user_id: Uuid, device_id: Uuid, session_token: String) -> Self {
        let now = Utc::now();
        Self {
            user_id,
            device_id,
            authenticated_at: now,
            expires_at: now + Duration::hours(24),
            session_token,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.expires_at > Utc::now()
    }
}

impl AppState {
    pub fn new(
        context: Arc<AppContext>,
        settings: Arc<Store>,
        metadata_provider: Arc<TmdbApiProvider>,
        admin_sessions: Arc<Mutex<HashMap<Uuid, AdminSessionInfo>>>,
        series_bundles_cache: Arc<SeriesBundlesCache>,
        movie_batches_cache: Arc<MovieBatchesCache>,
    ) -> Self {
        let ffmpeg = &context.config().ffmpeg;
        let pool = context.postgres().pool().clone();
        let cache = context.config().transcode_cache_dir();
        let tools = Tools::new(&ffmpeg.ffmpeg_path, &ffmpeg.ffprobe_path)
            .with_cache(cache.join("drivers"));
        let inspector = Arc::new(Inspector::new(tools.clone(), pool.clone()));
        let origins = Origins::open(
            pool.clone(),
            settings.home(),
            &context.config().direct.key_file,
        );
        let playbacks = Arc::new(Playbacks::new(
            Arc::clone(&inspector),
            Routes::new(tools),
            cache.join("hardware.json"),
            pool,
            origins.clone(),
        ));
        Self {
            media_connections: ferrex_core::database::repositories::connections::ConnectionRepository::new(context.postgres().pool().clone()),
            inspector,
            playbacks,
            music_audio: Default::default(),
            broadcast: Default::default(),
            context,
            discovery_model_settings_lock: Arc::new(Mutex::new(())),
            discovery_runtime: None,
            local_discovery_runtime: None,
            setup_code: SetupCode::default(),
            oidc: crate::handlers::users::auth::oidc::OpenId::from_environment(),
            metadata_provider,
            connections: Connections::open(settings.home()),
            origins,
            shares: Shares::default(),
            backups: Backups::open(settings.home()),
            settings,
            needs: Needs::default(),
            folders: Folders::default(),
            machine: Machine::default(),
            keeper: None,
            regular: Regular::default(),
            started_at: Utc::now(),
            admin_sessions,
            series_bundles_cache,
            movie_batches_cache,
        }
    }

    /// What the first account needs when the operator chose no setup token.
    pub fn setup_code(&self) -> &SetupCode {
        &self.setup_code
    }

    pub fn inspector(&self) -> &Arc<Inspector> {
        &self.inspector
    }

    pub fn playbacks(&self) -> &Arc<Playbacks> {
        &self.playbacks
    }

    pub fn with_discovery_runtime(
        mut self,
        runtime: Option<Arc<IntelligenceRunManager>>,
    ) -> Self {
        self.discovery_runtime = runtime;
        self
    }
    pub fn discovery_runtime(&self) -> Option<Arc<IntelligenceRunManager>> {
        self.discovery_runtime.clone()
    }
    pub fn with_local_discovery_runtime(
        mut self,
        runtime: Option<Arc<IntelligenceRunManager>>,
    ) -> Self {
        self.local_discovery_runtime = runtime;
        self
    }
    pub fn local_discovery_runtime(
        &self,
    ) -> Option<Arc<IntelligenceRunManager>> {
        self.local_discovery_runtime.clone()
    }
    /// Where titles and artwork come from, whether or not it has a key.
    pub fn metadata_provider(&self) -> &Arc<TmdbApiProvider> {
        &self.metadata_provider
    }

    pub fn discovery_tmdb(&self) -> Option<Arc<TmdbApiProvider>> {
        let provider = &self.metadata_provider;
        provider.is_configured().then(|| Arc::clone(provider))
    }

    /// What the server needs from its operator.
    pub fn needs(&self) -> &Needs {
        &self.needs
    }

    /// What the folders of libraries said last.
    pub fn folders(&self) -> &Folders {
        &self.folders
    }

    /// What was measured on the machine under the server.
    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    /// The server's backups.
    pub fn backups(&self) -> &Backups {
        &self.backups
    }

    pub fn with_keeper(mut self, keeper: Option<Keeper>) -> Self {
        self.keeper = keeper;
        self
    }

    /// What mirrors accounts and libraries in files. The demo has none.
    pub fn keeper(&self) -> Option<&Keeper> {
        self.keeper.as_ref()
    }

    /// What the server does again and again.
    pub fn regular(&self) -> &Regular {
        &self.regular
    }

    pub fn started_at(&self) -> DateTime<Utc> {
        self.started_at
    }

    /// The settings as they are now. Do not keep them: they can change.
    pub fn settings(&self) -> Arc<Settings> {
        self.settings.settings()
    }

    /// The settings with the files they come from.
    pub fn settings_store(&self) -> &Arc<Store> {
        &self.settings
    }

    /// Other programs that work with this server.
    pub fn connections(&self) -> &Connections {
        &self.connections
    }

    /// Providers and friends' servers that titles can play from.
    pub fn origins(&self) -> &Origins {
        &self.origins
    }

    /// What other servers use of this one.
    pub fn shares(&self) -> &Shares {
        &self.shares
    }

    pub fn context(&self) -> &AppContext {
        &self.context
    }

    pub fn context_handle(&self) -> Arc<AppContext> {
        Arc::clone(&self.context)
    }

    pub fn config(&self) -> &Config {
        self.context.config()
    }

    pub fn config_handle(&self) -> Arc<Config> {
        self.context.config_handle()
    }

    pub fn unit_of_work(&self) -> Arc<AppUnitOfWork> {
        self.context.unit_of_work()
    }

    pub fn postgres(&self) -> Arc<PostgresDatabase> {
        self.context.postgres()
    }

    pub fn scan_control(&self) -> Arc<ScanControlPlane> {
        self.context.scan_control()
    }

    pub fn thumbnail_service(&self) -> Arc<ThumbnailService> {
        self.context.thumbnail_service()
    }

    pub fn image_service(&self) -> Arc<ImageService> {
        self.context.image_service()
    }

    pub fn websocket_manager(&self) -> Arc<ConnectionManager> {
        self.context.websocket_manager()
    }

    pub fn companion_live(&self) -> Arc<crate::infra::companion_live::LiveHub> {
        self.context.companion_live()
    }

    pub fn auth_facade(&self) -> Arc<AuthApplicationFacade> {
        self.context.auth_facade()
    }

    pub fn auth_crypto(&self) -> Arc<AuthCrypto> {
        self.context.auth_crypto()
    }

    pub fn setup_claim_service(
        &self,
    ) -> Arc<SetupClaimService<dyn SetupClaimsRepository>> {
        self.context.setup_claim_service()
    }

    pub fn intelligence_runtime(&self) -> Option<Arc<IntelligenceRunManager>> {
        self.context.intelligence_runtime()
    }

    #[cfg(feature = "demo")]
    pub fn demo(&self) -> Option<Arc<DemoCoordinator>> {
        self.context.demo()
    }

    pub fn auth_service(&self) -> Arc<AuthenticationService> {
        self.auth_facade().auth_service()
    }

    pub fn device_trust_service(&self) -> Arc<DeviceTrustService> {
        self.auth_facade().device_trust_service()
    }

    pub fn pin_management_service(&self) -> Arc<PinManagementService> {
        self.auth_facade().pin_management_service()
    }

    pub async fn is_admin_authenticated_on_device(
        &self,
        device_id: Uuid,
    ) -> bool {
        let admin_sessions = self.admin_sessions.lock().await;
        admin_sessions
            .get(&device_id)
            .map(|session| session.is_valid())
            .unwrap_or(false)
    }

    pub async fn register_admin_session(
        &self,
        user_id: Uuid,
        device_id: Uuid,
        session_token: String,
    ) -> Result<(), anyhow::Error> {
        // Verify the user exists
        let unit_of_work = self.unit_of_work();
        let user = unit_of_work
            .users
            .get_user_by_id(user_id)
            .await?
            .ok_or_else(|| anyhow!("User not found"))?;

        // Defense-in-depth: verify the caller is an admin based on RBAC.
        // Admin middleware should already have enforced this at the route level,
        // but we re-check here to avoid accidental misuse.
        let perms = unit_of_work
            .rbac
            .get_user_permissions(user.id)
            .await
            .map_err(|err| anyhow!("Failed to load user permissions: {err}"))?;
        if !perms.has_role("admin") {
            return Err(anyhow!(
                "Admin access required to register admin sessions"
            ));
        }

        // Validate the provided session token belongs to the admin and has full scope
        let validated_session = self
            .auth_service()
            .validate_session_token(&session_token)
            .await
            .map_err(|err| {
                anyhow!("Failed to validate admin session: {err}")
            })?;

        if validated_session.user_id != user_id {
            return Err(anyhow!(
                "Session token does not belong to requesting admin"
            ));
        }

        if validated_session.scope != SessionScope::Full {
            return Err(anyhow!(
                "Session scope '{}' is not permitted for admin PIN registration",
                validated_session.scope
            ));
        }

        if let Some(bound_device) = validated_session.device_session_id
            && bound_device != device_id
        {
            return Err(anyhow!(
                "Session is bound to a different device (expected {device_id}, got {bound_device})"
            ));
        }

        let mut admin_sessions = self.admin_sessions.lock().await;
        let session_info =
            AdminSessionInfo::new(user_id, device_id, session_token);
        admin_sessions.insert(device_id, session_info);

        info!(
            "Admin session registered for device {} by user {}",
            device_id, user_id
        );
        Ok(())
    }

    pub async fn remove_admin_session(&self, device_id: Uuid) {
        let mut admin_sessions = self.admin_sessions.lock().await;
        if admin_sessions.remove(&device_id).is_some() {
            info!("Admin session removed for device {}", device_id);
        }
    }

    pub async fn cleanup_expired_admin_sessions(&self) {
        let mut admin_sessions = self.admin_sessions.lock().await;
        let initial_count = admin_sessions.len();
        admin_sessions.retain(|_, session| session.is_valid());
        let removed_count = initial_count - admin_sessions.len();

        if removed_count > 0 {
            info!("Cleaned up {} expired admin sessions", removed_count);
        }
    }

    pub async fn get_admin_session(
        &self,
        device_id: Uuid,
    ) -> Option<AdminSessionInfo> {
        let admin_sessions = self.admin_sessions.lock().await;
        admin_sessions
            .get(&device_id)
            .filter(|session| session.is_valid())
            .cloned()
    }
}
