use std::{fmt, sync::Arc};

#[cfg(feature = "demo")]
use crate::demo::DemoCoordinator;
use crate::infra::thumbnail_service::ThumbnailService;
use crate::{
    application::auth::AuthApplicationFacade,
    infra::{
        config::Config, scan::scan_manager::ScanControlPlane,
        websocket::ConnectionManager,
    },
};
use ferrex_core::domain::setup::SetupClaimService;
use ferrex_core::{
    application::{
        intelligence_runtime::IntelligenceRunManager,
        unit_of_work::AppUnitOfWork,
    },
    database::{
        PostgresDatabase, repository_ports::setup_claims::SetupClaimsRepository,
    },
    domain::users::auth::AuthCrypto,
    infra::media::image_service::ImageService,
};

#[derive(Clone)]
pub struct AppContext {
    shutdown: tokio_util::sync::CancellationToken,
    config: Arc<Config>,
    unit_of_work: Arc<AppUnitOfWork>,
    postgres: Arc<PostgresDatabase>,
    scan_control: Arc<ScanControlPlane>,
    thumbnail_service: Arc<ThumbnailService>,
    image_service: Arc<ImageService>,
    websocket_manager: Arc<ConnectionManager>,
    remote: crate::infra::remote::RemoteHub,
    companion_live: Arc<crate::infra::companion_live::LiveHub>,
    painter: crate::infra::wallpapers::Painter,
    auth_facade: Arc<AuthApplicationFacade>,
    auth_crypto: Arc<AuthCrypto>,
    setup_claim_service: Arc<SetupClaimService<dyn SetupClaimsRepository>>,
    intelligence_runtime: Option<Arc<IntelligenceRunManager>>,
    #[cfg(feature = "demo")]
    demo: Option<Arc<DemoCoordinator>>,
}

impl fmt::Debug for AppContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppContext").finish_non_exhaustive()
    }
}

impl AppContext {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: Arc<Config>,
        unit_of_work: Arc<AppUnitOfWork>,
        postgres: Arc<PostgresDatabase>,
        scan_control: Arc<ScanControlPlane>,
        thumbnail_service: Arc<ThumbnailService>,
        image_service: Arc<ImageService>,
        websocket_manager: Arc<ConnectionManager>,
        auth_facade: Arc<AuthApplicationFacade>,
        auth_crypto: Arc<AuthCrypto>,
        setup_claim_service: Arc<SetupClaimService<dyn SetupClaimsRepository>>,
        intelligence_runtime: Option<Arc<IntelligenceRunManager>>,
        #[cfg(feature = "demo")] demo: Option<Arc<DemoCoordinator>>,
    ) -> Self {
        let channels = ferrex_core::database::repositories::channels::PostgresChannelRepository::new(postgres.pool().clone());
        let remote =
            crate::infra::remote::RemoteHub::with_channels(Some(channels));
        remote.observe_revocations(auth_facade.auth_service().revocations());
        Self {
            shutdown: tokio_util::sync::CancellationToken::new(),
            config,
            unit_of_work,
            postgres,
            scan_control,
            thumbnail_service,
            image_service,
            websocket_manager,
            remote,
            companion_live: Arc::new(
                crate::infra::companion_live::LiveHub::default(),
            ),
            painter: Default::default(),
            auth_facade,
            auth_crypto,
            setup_claim_service,
            intelligence_runtime,
            #[cfg(feature = "demo")]
            demo,
        }
    }

    /// One application lifecycle signal shared by HTTP stream owners.
    pub fn shutdown_token(&self) -> tokio_util::sync::CancellationToken {
        self.shutdown.clone()
    }

    pub fn remote(&self) -> crate::infra::remote::RemoteHub {
        self.remote.clone()
    }

    pub fn config(&self) -> &Config {
        self.config.as_ref()
    }

    pub fn companion_live(&self) -> Arc<crate::infra::companion_live::LiveHub> {
        Arc::clone(&self.companion_live)
    }

    pub fn painter(&self) -> crate::infra::wallpapers::Painter {
        self.painter.clone()
    }

    pub fn config_handle(&self) -> Arc<Config> {
        Arc::clone(&self.config)
    }

    pub fn unit_of_work(&self) -> Arc<AppUnitOfWork> {
        Arc::clone(&self.unit_of_work)
    }

    pub fn postgres(&self) -> Arc<PostgresDatabase> {
        Arc::clone(&self.postgres)
    }

    pub fn scan_control(&self) -> Arc<ScanControlPlane> {
        Arc::clone(&self.scan_control)
    }

    pub fn thumbnail_service(&self) -> Arc<ThumbnailService> {
        Arc::clone(&self.thumbnail_service)
    }

    pub fn image_service(&self) -> Arc<ImageService> {
        Arc::clone(&self.image_service)
    }

    pub fn websocket_manager(&self) -> Arc<ConnectionManager> {
        Arc::clone(&self.websocket_manager)
    }

    pub fn auth_facade(&self) -> Arc<AuthApplicationFacade> {
        Arc::clone(&self.auth_facade)
    }

    pub fn auth_crypto(&self) -> Arc<AuthCrypto> {
        Arc::clone(&self.auth_crypto)
    }

    pub fn setup_claim_service(
        &self,
    ) -> Arc<SetupClaimService<dyn SetupClaimsRepository>> {
        Arc::clone(&self.setup_claim_service)
    }

    pub fn intelligence_runtime(&self) -> Option<Arc<IntelligenceRunManager>> {
        self.intelligence_runtime.clone()
    }

    #[cfg(feature = "demo")]
    pub fn demo(&self) -> Option<Arc<DemoCoordinator>> {
        self.demo.clone()
    }
}
