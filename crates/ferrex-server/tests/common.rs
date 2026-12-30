use std::{collections::HashMap, sync::Arc, time::Duration};

use anyhow::{Context, Result, anyhow};
use axum::Router;
use ferrex_core::domain::scan::orchestration::{
    budget::InMemoryBudget,
    config::OrchestratorConfig,
    persistence::{PostgresCursorRepository, PostgresQueueService},
};
#[cfg(feature = "demo")]
use ferrex_server::demo::{DemoCoordinator, DemoPlanProvider};
use ferrex_server::{
    application::auth::AuthApplicationFacade,
    handlers::users::UserService,
    infra::{
        app_context::AppContext,
        app_state::AppState,
        cache::{MovieBatchesCache, SeriesBundlesCache},
        config::{ConfigLoad, ConfigLoader, ScannerConfig},
        orchestration::ScanOrchestrator,
        scan::scan_manager::ScanControlPlane,
        startup::StartupHooks,
        thumbnail_service::ThumbnailService,
        websocket::ConnectionManager,
    },
    routes::create_api_router,
};

#[cfg(feature = "demo")]
use ferrex_core::domain::demo::DemoSeedOptions;
use ferrex_core::domain::setup::SetupClaimService;
use ferrex_core::{
    application::{
        intelligence_runtime::{
            IntelligenceRunManager, IntelligenceRunManagerConfig,
        },
        unit_of_work::AppUnitOfWork,
    },
    database::PostgresDatabase,
    domain::{
        intelligence::IntelligenceModelProvider,
        users::auth::{
            AuthCrypto,
            domain::{
                AuthenticationService, DeviceSessionRepository,
                DeviceTrustService, PinManagementService,
                UserAuthenticationRepository,
                repositories::{
                    AuthEventRepository, AuthSessionRepository,
                    DeviceChallengeRepository, RefreshTokenRepository,
                },
            },
            infrastructure::repositories::{
                PostgresAuthEventRepository, PostgresAuthSessionRepository,
                PostgresDeviceChallengeRepository,
                PostgresDeviceSessionRepository,
                PostgresRefreshTokenRepository, PostgresUserAuthRepository,
            },
        },
    },
    infra::{image_service::ImageService, providers::TmdbApiProvider},
};
use sqlx::PgPool;
use tempfile::TempDir;
use tokio::sync::Mutex;

// Code is used by test modules, but not in this scope
#[allow(unused)]
#[derive(Debug)]
pub struct TestApp {
    pub router: Router<AppState>,
    pub state: AppState,
    _tempdir: TempDir,
}

#[allow(unused)]
impl TestApp {
    pub fn into_parts(self) -> (Router<AppState>, AppState, TempDir) {
        (self.router, self.state, self._tempdir)
    }
}

#[allow(unused)]
pub async fn build_test_app_with_hooks<H: StartupHooks>(
    pool: PgPool,
    hooks: &H,
) -> Result<TestApp> {
    build_test_app_internal(
        pool,
        hooks,
        None,
        false,
        None,
        None,
        #[cfg(feature = "demo")]
        None,
    )
    .await
}

#[allow(unused)]
pub async fn build_test_app_with_hooks_and_intelligence_provider<
    H: StartupHooks,
>(
    pool: PgPool,
    hooks: &H,
    config: IntelligenceRunManagerConfig,
    provider: Arc<dyn IntelligenceModelProvider>,
) -> Result<TestApp> {
    build_test_app_internal(
        pool,
        hooks,
        None,
        false,
        Some((config, provider)),
        None,
        #[cfg(feature = "demo")]
        None,
    )
    .await
}

#[allow(unused)]
#[cfg(feature = "demo")]
pub async fn build_test_demo_app_with_hooks<H: StartupHooks>(
    pool: PgPool,
    hooks: &H,
    demo_options: DemoSeedOptions,
    demo_plan_provider: Arc<dyn DemoPlanProvider>,
) -> Result<TestApp> {
    build_test_app_internal(
        pool,
        hooks,
        None,
        false,
        None,
        None,
        Some((demo_options, demo_plan_provider)),
    )
    .await
}

#[allow(unused)]
pub async fn build_test_app_with_transport_security<H: StartupHooks>(
    pool: PgPool,
    hooks: &H,
) -> Result<TestApp> {
    build_test_app_internal(
        pool,
        hooks,
        None,
        true,
        None,
        None,
        #[cfg(feature = "demo")]
        None,
    )
    .await
}

#[allow(unused)]
pub async fn build_test_app_with_media_root<H: StartupHooks>(
    pool: PgPool,
    hooks: &H,
    root: std::path::PathBuf,
) -> Result<TestApp> {
    build_test_app_internal(
        pool,
        hooks,
        Some((root, None)),
        false,
        None,
        None,
        #[cfg(feature = "demo")]
        None,
    )
    .await
}

/// Normal server startup with a particular operator setting layer.
/// No process-global environment changes for opt-in tests.
#[allow(unused)]
pub async fn build_test_app_with_presets<H: StartupHooks>(
    pool: PgPool,
    hooks: &H,
    root: std::path::PathBuf,
    layer: ferrex_settings::Layer,
) -> Result<TestApp> {
    build_test_app_from_presets(pool, hooks, root, layer, None).await
}

/// A restart can apply new operator settings while keeping server identity
/// and the stored program key grants.
#[allow(unused)]
pub async fn build_test_app_from_presets<H: StartupHooks>(
    pool: PgPool,
    hooks: &H,
    root: std::path::PathBuf,
    layer: ferrex_settings::Layer,
    folder: Option<TempDir>,
) -> Result<TestApp> {
    build_test_app_internal(
        pool,
        hooks,
        Some((root, Some(layer))),
        false,
        None,
        folder,
        #[cfg(feature = "demo")]
        None,
    )
    .await
}

/// The same server after a restart, with the folder that it had.
#[allow(unused)]
pub async fn build_test_app_again<H: StartupHooks>(
    pool: PgPool,
    hooks: &H,
    folder: TempDir,
) -> Result<TestApp> {
    build_test_app_internal(
        pool,
        hooks,
        None,
        false,
        None,
        Some(folder),
        #[cfg(feature = "demo")]
        None,
    )
    .await
}

async fn build_test_app_internal<H: StartupHooks>(
    pool: PgPool,
    hooks: &H,
    media_root: Option<(std::path::PathBuf, Option<ferrex_settings::Layer>)>,
    enforce_transport_security: bool,
    intelligence: Option<(
        IntelligenceRunManagerConfig,
        Arc<dyn IntelligenceModelProvider>,
    )>,
    folder: Option<TempDir>,
    #[cfg(feature = "demo")] demo: Option<(
        DemoSeedOptions,
        Arc<dyn DemoPlanProvider>,
    )>,
) -> Result<TestApp> {
    // SAFETY: tests run in isolation and set the env var before any child threads read it.
    unsafe {
        std::env::set_var("FERREX_DISABLE_FFMPEG", "1");
        // Prevent host-level setup tokens from constraining the default claim flow path.
        std::env::remove_var("FERREX_SETUP_TOKEN");
    }

    let tempdir = match folder {
        Some(folder) => folder,
        None => tempfile::tempdir()
            .context("failed to create temporary directory")?,
    };
    let cache_root = tempdir.path().join("cache");
    let transcode_cache_dir = cache_root.join("transcode");
    let thumbnail_cache_dir = cache_root.join("thumbnails");
    let image_cache_dir = cache_root.join("images");

    std::fs::create_dir_all(&transcode_cache_dir)
        .context("failed to create transcode cache directory")?;
    std::fs::create_dir_all(&thumbnail_cache_dir)
        .context("failed to create thumbnail cache directory")?;
    std::fs::create_dir_all(&image_cache_dir)
        .context("failed to create image cache directory")?;

    let env_file = tempdir.path().join("test.env");
    std::fs::write(
        &env_file,
        format!(
            "DEV_MODE=true\n\
             SERVER_HOST=127.0.0.1\n\
             SERVER_PORT=0\n\
             CACHE_DIR={}\n\
             IMAGE_CACHE_DIR={}\n\
             TRANSCODE_CACHE_DIR={}\n\
             THUMBNAIL_CACHE_DIR={}\n\
             FFMPEG_PATH=ffmpeg\n\
             FFPROBE_PATH=ffprobe\n\
             CORS_ALLOWED_ORIGINS=\n\
             CORS_ALLOWED_METHODS=GET,POST\n\
             CORS_ALLOWED_HEADERS=authorization\n\
             CORS_ALLOW_CREDENTIALS=false\n\
             ENFORCE_HTTPS=false\n\
             TRUST_PROXY_HEADERS=false\n\
             HSTS_MAX_AGE=31536000\n\
             HSTS_INCLUDE_SUBDOMAINS=false\n\
             HSTS_PRELOAD=false\n\
             AUTH_PASSWORD_PEPPER=test-pepper\n\
             AUTH_TOKEN_KEY=test-token-key\n",
            cache_root.display(),
            image_cache_dir.display(),
            transcode_cache_dir.display(),
            thumbnail_cache_dir.display(),
        ),
    )
    .context("failed to write test config env file")?;

    let ConfigLoad {
        mut config, store, ..
    } = ConfigLoader::new()
        .with_path(&env_file)
        .with_home(tempdir.path().join("home"))
        .load()
        .context("failed to load test config")?;
    config.database.primary_url = None;
    config.media.root = None;
    if let Some((root, settings)) = media_root {
        config.media.root = Some(root);
        if let Some(layer) = settings {
            config.settings = Arc::new(config.settings.with_set(layer));
        } else {
            // This fixture exercises both legacy private clips and music.
            // Production operators opt in independently.
            use ferrex_settings::{Layer, Value, catalog::experimental};
            let mut library_types = Layer::default();
            library_types
                .set(experimental::MUSIC.setting(), Some(Value::Switch(true)));
            config.settings = Arc::new(config.settings.with_set(library_types));
            config.media.catalog_rehearsal = true;
        }
    }
    config.cors.allowed_origins.clear();
    config.cors.allowed_methods = vec!["GET".into(), "POST".into()];
    config.cors.allowed_headers = vec!["authorization".into()];
    config.cors.allow_credentials = false;
    config.auth.setup_token = None;
    config.scanner = ScannerConfig::default();
    if enforce_transport_security {
        config.dev_mode = false;
        config.security.enforce_https = true;
    }

    let postgres = Arc::new(PostgresDatabase::from_pool(pool.clone()));
    let unit_of_work = Arc::new(
        AppUnitOfWork::from_postgres(postgres.clone())
            .map_err(|err| anyhow!("failed to build unit of work: {err}"))?,
    );
    let unit_of_work = ferrex_server::infra::settings::with_sign_in_rules(
        &unit_of_work,
        &store,
    );

    #[cfg(feature = "demo")]
    let demo_coordinator =
        if let Some((demo_options, demo_plan_provider)) = demo {
            let coordinator = Arc::new(
                DemoCoordinator::bootstrap_with_provider(
                    &mut config,
                    demo_options,
                    demo_plan_provider,
                )
                .await
                .context("failed to bootstrap demo coordinator")?,
            );
            coordinator
                .sync_database(unit_of_work.clone())
                .await
                .context("failed to sync demo libraries")?;
            Some(coordinator)
        } else {
            None
        };

    let image_service = Arc::new(ImageService::new(
        unit_of_work.media_files_read.clone(),
        unit_of_work.images.clone(),
        image_cache_dir,
    ));

    let thumbnail_service = Arc::new(
        ThumbnailService::new(
            cache_root.clone(),
            unit_of_work.media_files_read.clone(),
        )
        .context("failed to construct thumbnail service")?,
    );

    let tmdb_provider = Arc::new(TmdbApiProvider::new());

    let queue_service: Arc<PostgresQueueService> = Arc::new(
        PostgresQueueService::new(pool.clone())
            .await
            .map_err(|err| anyhow!("failed to create queue service: {err}"))?,
    );
    let cursor_repository =
        Arc::new(PostgresCursorRepository::new(pool.clone()));
    let orchestrator_config = OrchestratorConfig::default();
    let budget =
        Arc::new(InMemoryBudget::new(orchestrator_config.budget.clone()));
    let orchestrator = Arc::new(
        ScanOrchestrator::new(
            orchestrator_config,
            tmdb_provider.clone(),
            image_service.clone(),
            unit_of_work.clone(),
            queue_service.clone(),
            cursor_repository,
            budget,
            ferrex_core::domain::scan::actors::folder::ScannerFileFilterPolicy::default(),
        )
        .map_err(|err| {
            anyhow!("failed to initialise scan orchestrator: {err}")
        })?,
    );

    let scan_control = Arc::new(ScanControlPlane::with_quiescence_window(
        unit_of_work.clone(),
        orchestrator,
        Duration::from_secs(1),
    ));

    let auth_crypto = Arc::new(
        AuthCrypto::new("integration-test-pepper", "integration-test-hmac")
            .context("failed to initialise AuthCrypto")?,
    );

    let user_auth_repo: Arc<dyn UserAuthenticationRepository> =
        Arc::new(PostgresUserAuthRepository::new(pool.clone()));
    let device_repo: Arc<dyn DeviceSessionRepository> = Arc::new(
        PostgresDeviceSessionRepository::new(pool.clone(), auth_crypto.clone()),
    );
    let refresh_repo: Arc<dyn RefreshTokenRepository> =
        Arc::new(PostgresRefreshTokenRepository::new(pool.clone()));
    let auth_revocations = ferrex_core::domain::users::auth::domain::services::AuthRevocations::default();
    let session_repo: Arc<dyn AuthSessionRepository> = Arc::new(
        PostgresAuthSessionRepository::new(pool.clone())
            .with_revocations(auth_revocations.clone()),
    );
    let event_repo: Arc<dyn AuthEventRepository> =
        Arc::new(PostgresAuthEventRepository::new(pool.clone()));

    let challenge_repo: Arc<dyn DeviceChallengeRepository> =
        Arc::new(PostgresDeviceChallengeRepository::new(pool.clone()));

    let auth_service = Arc::new(
        AuthenticationService::new(
            user_auth_repo.clone(),
            device_repo.clone(),
            refresh_repo.clone(),
            session_repo.clone(),
            auth_crypto.clone(),
        )
        .with_revocations(auth_revocations)
        .with_event_repository(event_repo.clone())
        .with_challenge_repository(challenge_repo.clone())
        .with_transaction_pool(pool.clone()),
    );

    let device_trust_service = Arc::new(DeviceTrustService::new(
        user_auth_repo.clone(),
        device_repo.clone(),
        event_repo.clone(),
        session_repo.clone(),
        refresh_repo.clone(),
    ));

    let pin_service = Arc::new(PinManagementService::new(
        user_auth_repo.clone(),
        device_repo.clone(),
        event_repo.clone(),
        auth_crypto.clone(),
    ));

    let auth_facade = Arc::new(AuthApplicationFacade::new(
        auth_service.clone(),
        device_trust_service,
        pin_service,
        unit_of_work.clone(),
    ));

    let setup_claim_service = Arc::new(SetupClaimService::new(
        unit_of_work.setup_claims.clone(),
        auth_crypto.clone(),
    ));

    let intelligence_runtime = intelligence.map(|(config, provider)| {
        Arc::new(IntelligenceRunManager::from_repositories(
            config,
            unit_of_work.intelligence.clone(),
            unit_of_work.query.clone(),
            provider,
        ))
    });

    let config_arc = Arc::new(config);
    let websocket_manager = Arc::new(ConnectionManager::new());
    let admin_sessions = Arc::new(Mutex::new(HashMap::new()));
    let app_context = Arc::new(AppContext::new(
        Arc::clone(&config_arc),
        unit_of_work.clone(),
        postgres.clone(),
        scan_control.clone(),
        thumbnail_service.clone(),
        image_service.clone(),
        Arc::clone(&websocket_manager),
        Arc::clone(&auth_facade),
        auth_crypto.clone(),
        setup_claim_service.clone(),
        intelligence_runtime,
        #[cfg(feature = "demo")]
        demo_coordinator.clone(),
    ));

    let state = AppState::new(
        app_context,
        store,
        tmdb_provider,
        admin_sessions,
        Arc::new(SeriesBundlesCache::new()),
        Arc::new(MovieBatchesCache::new()),
    );

    hooks
        .run(
            state.context_handle(),
            &state,
            #[cfg(feature = "demo")]
            demo_coordinator.clone(),
        )
        .await
        .context("startup hooks failed")?;

    UserService::new(&state)
        .ensure_admin_role_exists()
        .await
        .context("failed to seed RBAC defaults")?;

    let router = create_api_router(state.clone());

    Ok(TestApp {
        router,
        state,
        _tempdir: tempdir,
    })
}

/// What the administration service does by itself. Fixtures that write an
/// account directly need it: without a role nobody may play anything.
#[allow(unused)]
pub async fn give_role(
    state: &AppState,
    user: uuid::Uuid,
    name: &str,
) -> Result<()> {
    let rbac = &state.unit_of_work().rbac;
    let roles = rbac.get_all_roles().await?;
    let role = roles.iter().find(|role| role.name == name);
    let role = role.context("a seeded role")?.id;
    rbac.assign_user_role(user, role, user).await?;
    Ok(())
}

/// Provision a synthetic account through the administration service, then use
/// the real login route. Public registration is intentionally never exercised
/// as a successful account-creation path by regression fixtures.
#[allow(unused)]
pub async fn create_test_account(
    server: &axum_test::TestServer,
    state: &AppState,
    username: &str,
) -> Result<(uuid::Uuid, String)> {
    let user = UserService::new(state)
        .create_user(ferrex_server::handlers::users::CreateUserParams {
            username: username.into(),
            display_name: username.into(),
            password: "Password#123".into(),
            is_active: true,
            ..Default::default()
        })
        .await?;
    let response = server.post(ferrex_core::api::routes::v1::auth::LOGIN)
        .json(&serde_json::json!({"username": username, "password": "Password#123"})).await;
    response.assert_status_ok();
    let body: serde_json::Value = response.json();
    let token = body["data"]["access_token"]
        .as_str()
        .ok_or_else(|| anyhow!("test login token missing"))?;
    Ok((user.id, token.into()))
}
