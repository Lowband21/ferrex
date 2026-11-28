//! # Ferrex Server
//!
//! High-performance media server.
//!
//! ## Overview
//!
//! Ferrex Server is a comprehensive media streaming solution that provides:
//!
//! - **Media Streaming**: Simple direct streaming with transcoding on the way
//! - **User Management**: Opaque session tokens with refresh rotation and device tracking
//! - **Watch Progress**: Automatic progress tracking and "continue watching" features
//! - **Synchronized Playback**: Real-time synchronized viewing sessions via WebSocket (Soon)
//! - **Library Management**: Automatic media scanning and metadata enrichment
//!
//! ## Architecture
//!
//! The server is built on Axum and uses:
//! - PostgreSQL for persistent storage
//! - Redis for caching and session management
//! - FFmpeg for transcoding
//! - TMDB for metadata
// ```

use ferrex_core::{
    application::{
        intelligence_runtime::{
            IntelligenceRunManager, IntelligenceRunManagerConfig,
        },
        unit_of_work::AppUnitOfWork,
    },
    database::{
        PostgresDatabase, context::DatabaseContext,
        repository_ports::media_files::MediaFileFilter,
    },
    domain::{
        intelligence::IntelligenceModelProvider,
        users::auth::{
            AuthCrypto,
            domain::{
                repositories::{
                    AuthEventRepository, AuthSessionRepository,
                    DeviceChallengeRepository, DeviceSessionRepository,
                    RefreshTokenRepository, UserAuthenticationRepository,
                },
                services::{
                    AuthenticationService, DeviceTrustService,
                    PinManagementService,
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
    infra::{
        intelligence::{
            OpenAiCompatibleProvider, OpenAiCompatibleProviderConfig,
        },
        media::{image_service::ImageService, providers::TmdbApiProvider},
    },
    types::LibraryReference,
};

use ferrex_server::{
    application::auth::AuthApplicationFacade,
    db::validate_primary_database_url,
    infra::{
        app_context::AppContext,
        app_state::AppState,
        cache::{MovieBatchesCache, SeriesBundlesCache},
        config::{
            Config, ConfigLoad, ConfigLoader, HstsSettings, RateLimitSource,
            loader::db_url::{
                DatabaseUrlSource, resolve_effective_database_url_with_source,
            },
        },
        orchestration::ScanOrchestrator,
        postgres_tuning,
        scan::scan_manager::ScanControlPlane,
        startup::{ProdStartupHooks, StartupHooks},
        websocket,
    },
    routes,
};

#[cfg(feature = "demo")]
use ferrex_server::{db::derive_demo_database_url, demo::DemoCoordinator};

use anyhow::Context;
use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    http::{HeaderValue, Method, StatusCode},
    response::{Json, Response},
    routing::get,
};
use chrono::Utc;
use clap::{Args as ClapArgs, Parser, Subcommand};
use ferrex_core::domain::scan::orchestration::LibraryActorConfig;
use ferrex_core::domain::setup::SetupClaimService;
use ferrex_server::handlers::users::auth::tls::{
    TlsCertConfig, create_tls_acceptor,
};
use ferrex_server::infra::thumbnail_service::ThumbnailService;
use serde_json::{Value, json};
use sqlx::postgres::PgConnectOptions;
use std::{
    collections::HashMap, net::SocketAddr, path::PathBuf, str::FromStr,
    sync::Arc, time::Duration,
};
use tokio::sync::Mutex;
use tower_http::{
    cors::{AllowHeaders, AllowMethods, AllowOrigin, CorsLayer},
    trace::TraceLayer,
};
use tracing::{error, info, warn};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
use uuid::Uuid;

/// CLI entry point
#[derive(Parser, Debug)]
#[command(name = "ferrex-server")]
#[command(
    about = "High-performance media server with real-time transcoding and streaming"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    #[command(flatten)]
    serve: ServeArgs,
}

#[derive(ClapArgs, Debug, Clone)]
struct ServeArgs {
    /// Path to TLS certificate file (PEM format)
    #[arg(long, env = "TLS_CERT_PATH")]
    cert: Option<PathBuf>,

    /// Path to TLS private key file (PEM format)
    #[arg(long, env = "TLS_KEY_PATH")]
    key: Option<PathBuf>,

    /// Server port (overrides config)
    #[arg(short, long, env = "SERVER_PORT")]
    port: Option<u16>,

    /// Server host (overrides config)
    #[arg(long, env = "SERVER_HOST")]
    host: Option<String>,

    /// Minimum TLS version to allow (e.g., 1.3 or 1.2). Defaults to 1.3.
    #[arg(long, env = "TLS_MIN_VERSION")]
    tls_min_version: Option<String>,

    /// Comma-separated TLS cipher suites to allow (TLS 1.3 names).
    /// Example: TLS13_AES_256_GCM_SHA384,TLS13_CHACHA20_POLY1305_SHA256
    #[arg(long, env = "TLS_CIPHER_SUITES")]
    tls_cipher_suites: Option<String>,

    /// Reset any pending setup claim codes and exit
    #[arg(long, env = "FERREX_RESET_CLAIMS", default_value_t = false)]
    claim_reset: bool,

    /// Enable demo mode with synthetic media, demo database, and default user
    #[cfg(feature = "demo")]
    #[arg(long, env = "FERREX_DEMO_MODE", default_value_t = false)]
    demo: bool,
}

#[derive(Debug, Subcommand)]
enum Command {
    #[command(subcommand)]
    Db(DbCommand),
}

#[derive(Debug, Subcommand)]
enum DbCommand {
    /// Run database preflight checks (privileges + extensions) and exit
    Preflight,
    /// Apply database migrations and exit (runs preflight first)
    Migrate,
}

fn main() -> anyhow::Result<()> {
    ferrex_server::infra::lifecycle::run_with_bounded_runtime(
        async_main(),
        Duration::from_secs(1),
    )?
}

async fn async_main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    if let Some(command) = cli.command {
        match command {
            Command::Db(DbCommand::Preflight) => {
                run_db_preflight(&cli.serve).await?;
                return Ok(());
            }
            Command::Db(DbCommand::Migrate) => {
                run_db_migrate(&cli.serve).await?;
                return Ok(());
            }
        }
    }

    run_server(cli.serve).await
}

async fn run_db_preflight(args: &ServeArgs) -> anyhow::Result<()> {
    let ConfigBootstrap { database_url, .. } =
        load_runtime_config(args).await?;
    let pg = PostgresDatabase::new(&database_url, None)
        .await
        .context("failed to connect to PostgreSQL for preflight")?;
    pg.preflight_only()
        .await
        .context("database preflight failed")?;
    info!("Database preflight passed");
    Ok(())
}

async fn run_db_migrate(args: &ServeArgs) -> anyhow::Result<()> {
    let ConfigBootstrap { database_url, .. } =
        load_runtime_config(args).await?;
    let pg = PostgresDatabase::new(&database_url, None)
        .await
        .context("failed to connect to PostgreSQL for migration")?;
    pg.initialize_schema()
        .await
        .context("database migration failed")?;
    info!("Database migrations applied successfully");
    Ok(())
}

fn build_hsts_header(settings: &HstsSettings) -> Option<HeaderValue> {
    let mut directives = vec![format!("max-age={}", settings.max_age)];
    if settings.include_subdomains {
        directives.push("includeSubDomains".to_string());
    }
    if settings.preload {
        directives.push("preload".to_string());
    }

    let header = directives.join("; ");
    HeaderValue::from_str(&header).ok()
}

struct ConfigBootstrap {
    config: Arc<Config>,
    tmdb_provider: Arc<TmdbApiProvider>,
    database_url: String,
    with_cache: bool,
    #[cfg(feature = "demo")]
    demo_coordinator: Option<Arc<DemoCoordinator>>,
}

async fn load_runtime_config(
    args: &ServeArgs,
) -> anyhow::Result<ConfigBootstrap> {
    let ConfigLoad {
        mut config,
        warnings,
    } = ConfigLoader::new()
        .load()
        .context("failed to load configuration")?;
    let config_warnings = warnings;

    if let Some(port) = args.port {
        config.server.port = port;
    }
    if let Some(host) = args.host.clone() {
        config.server.host = host;
    }

    #[cfg(feature = "demo")]
    let mut demo_coordinator: Option<Arc<DemoCoordinator>> = None;

    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                // Quieter defaults with focused scan summaries. Override via RUST_LOG.
                "info,scan::summary=info,scan::queue=info,scan::seed=info,tower_http=warn".into()
            }),
        )
        .with(tracing_subscriber::fmt::layer())
        .init();

    if config.metadata.env_file_loaded {
        info!("loaded .env file");
    }

    if let Some(source) = config.metadata.rate_limit_source.as_ref() {
        match source {
            RateLimitSource::EnvPath(path) => {
                info!(path = %path.display(), "rate limiter config loaded from env path")
            }
            RateLimitSource::EnvInline => {
                info!("rate limiter config loaded from inline environment json")
            }
            RateLimitSource::FilePath(path) => {
                info!(path = %path.display(), "rate limiter config loaded from file")
            }
            RateLimitSource::FileInline(path) => {
                info!(path = %path.display(), "rate limiter config loaded inline from file")
            }
        }
    }

    if !config_warnings.is_empty() {
        for warning in &config_warnings.items {
            match &warning.hint {
                Some(hint) => {
                    warn!(message = %warning.message, hint = %hint, "configuration warning")
                }
                None => {
                    warn!(message = %warning.message, "configuration warning")
                }
            }
        }
    }

    let queue_cfg = &config.scanner.orchestrator.queue;
    let budget_cfg = &config.scanner.orchestrator.budget;
    info!(
        scanner.max_parallel_scans = queue_cfg.max_parallel_scans,
        scanner.max_parallel_scans_per_device =
            queue_cfg.max_parallel_scans_per_device,
        scanner.budget_library_scan_limit = budget_cfg.library_scan_limit,
        scanner.actor_outstanding_cap =
            config.scanner.library_actor_max_outstanding_jobs,
        scanner.quiescence_ms = config.scanner.quiescence_window_ms,
        "scanner configuration in effect"
    );
    if let Some(media_root) = &config.media.root {
        info!("Media root: {}", media_root.display());
    } else {
        warn!(
            "No MEDIA_ROOT configured - will require path parameter for scans"
        );
    }

    info!(
        cache.root = %config.cache_root().display(),
        cache.transcode = %config.transcode_cache_dir().display(),
        cache.thumbnails = %config.thumbnail_cache_dir().display(),
        "cache directories prepared"
    );

    let tmdb_provider = Arc::new(TmdbApiProvider::new());

    #[cfg(feature = "demo")]
    if args.demo {
        let coordinator =
            DemoCoordinator::bootstrap(&mut config, tmdb_provider.clone())
                .await?;
        demo_coordinator = Some(Arc::new(coordinator));
        info!("Demo mode enabled - synthetic media tree prepared");
    }

    #[allow(unused_mut)]
    let (mut database_url, _url_source): (String, &str) =
        match resolve_effective_database_url_with_source(&config) {
            Some((url, DatabaseUrlSource::Config)) => (url, "config"),
            Some((url, DatabaseUrlSource::Env)) => (url, "PG env"),
            None => {
                error!(
                    "DATABASE_URL, PGDATABASE, or DATABASE_NAME must be provided for PostgreSQL connections"
                );
                return Err(anyhow::anyhow!(
                    "No PostgreSQL connection configuration found"
                ));
            }
        };

    validate_primary_database_url(&database_url)?;

    #[cfg(feature = "demo")]
    if demo_coordinator.is_some() {
        database_url = derive_demo_database_url(&database_url)?;
        config.database.primary_url = Some(database_url.clone());
    }

    if !(database_url.starts_with("postgres://")
        || database_url.starts_with("postgresql://"))
    {
        error!("Only PostgreSQL database URLs are supported");
        return Err(anyhow::anyhow!(
            "Invalid database URL: must start with postgres:// or postgresql://"
        ));
    }

    info!("Connecting to PostgreSQL at url: {}", database_url);

    config.database.primary_url = Some(database_url.clone());

    let config = Arc::new(config);
    let with_cache = config.redis.is_some();

    Ok(ConfigBootstrap {
        config,
        tmdb_provider,
        database_url,
        with_cache,
        #[cfg(feature = "demo")]
        demo_coordinator,
    })
}

struct ResourceBootstrap {
    context: Arc<AppContext>,
    state: AppState,
}

#[allow(clippy::too_many_arguments)]
async fn wire_app_resources(
    config: Arc<Config>,
    database_url: &str,
    tuning_statements: Option<Vec<String>>,
    tmdb_provider: Arc<TmdbApiProvider>,
    with_cache: bool,
    #[cfg(feature = "demo")] demo_coordinator: Option<Arc<DemoCoordinator>>,
) -> anyhow::Result<ResourceBootstrap> {
    let db_context = match DatabaseContext::connect_postgres(
        database_url,
        tuning_statements,
    )
    .await
    {
        Ok(context) => {
            info!("Successfully connected to PostgreSQL");
            context
        }
        Err(connect_error) => {
            error!(
                error = %connect_error,
                "PostgreSQL connection failed. Connection URL: \n {}", database_url
            );
            return Err(anyhow::anyhow!(
                "Database connection failed: {}",
                connect_error
            ));
        }
    };

    let postgres_backend = db_context.postgres();

    match postgres_backend.initialize_schema().await {
        Ok(()) => {
            info!("Database schema initialized successfully");
        }
        Err(e) => {
            error!("Failed to initialize database schema: {}", e);
            return Err(anyhow::anyhow!("Database migration failed: {}", e));
        }
    }

    let unit_of_work = db_context.unit_of_work();
    let postgres_pool = postgres_backend.pool().clone();

    #[cfg(feature = "demo")]
    if let Some(coordinator) = demo_coordinator.as_ref() {
        let seeded = coordinator.sync_database(unit_of_work.clone()).await?;
        info!(
            demo_library_count = seeded.len(),
            "Demo libraries synchronised"
        );
    }

    let tmdb_api_key = std::env::var("TMDB_API_KEY").ok();
    match &tmdb_api_key {
        Some(key) => info!("TMDB API key configured (length: {})", key.len()),
        None => {
            warn!("TMDB_API_KEY not set - metadata fetching will be limited")
        }
    }

    let thumbnail_service = Arc::new(
        ThumbnailService::new(
            config.cache_root().to_path_buf(),
            unit_of_work.media_files_read.clone(),
        )
        .expect("Failed to initialize thumbnail service"),
    );

    let download_concurrency = std::env::var("IMAGE_DOWNLOAD_CONCURRENCY")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(12);
    let image_service = Arc::new(ImageService::new_with_concurrency(
        unit_of_work.media_files_read.clone(),
        unit_of_work.images.clone(),
        config.image_cache_dir().to_path_buf(),
        download_concurrency,
    ));

    let orchestrator = Arc::new(
        ScanOrchestrator::postgres(
            config.scanner.orchestrator.clone(),
            postgres_backend.clone(),
            tmdb_provider.clone(),
            image_service.clone(),
            unit_of_work.clone(),
            ferrex_core::domain::scan::actors::folder::ScannerFileFilterPolicy::new(
                config.scanner.video_extensions.clone(),
                config.scanner.ignored_extensions.clone(),
            ),
        )
        .await?,
    );

    let libraries = unit_of_work
        .libraries
        .list_libraries()
        .await
        .map_err(|err| anyhow::anyhow!("failed to list libraries: {err}"))?;

    #[cfg(feature = "demo")]
    let libraries: Vec<_> = if demo_coordinator.is_some() {
        libraries
            .into_iter()
            .filter(|library| {
                ferrex_core::domain::demo::is_demo_library(&library.id)
            })
            .collect()
    } else {
        libraries
    };

    let mut watch_enabled = 0usize;
    for library in &libraries {
        if library.watch_for_changes {
            watch_enabled += 1;
        }

        let actor_config = LibraryActorConfig {
            library: LibraryReference {
                id: library.id,
                name: library.name.clone(),
                library_type: library.library_type,
                paths: library.paths.clone(),
            },
            root_paths: library.paths.clone(),
            max_outstanding_jobs: config
                .scanner
                .library_actor_max_outstanding_jobs,
        };

        orchestrator
            .register_library(actor_config, library.watch_for_changes)
            .await
            .with_context(|| {
                format!("failed to register library {}", library.name)
            })?;
    }

    info!(
        registered = libraries.len(),
        watchers_enabled = watch_enabled,
        watchers_disabled = libraries.len().saturating_sub(watch_enabled),
        "libraries registered with orchestrator"
    );

    orchestrator.start().await?;

    let quiescence =
        Duration::from_millis(config.scanner.quiescence_window_ms.max(1));
    let scan_control = Arc::new(ScanControlPlane::with_quiescence_window(
        unit_of_work.clone(),
        orchestrator,
        quiescence,
    ));
    let rehydrated_runs = scan_control
        .rehydrate_active_runs()
        .await
        .context("failed to rehydrate active library scan runs")?;
    if rehydrated_runs > 0 {
        info!(rehydrated_runs, "rehydrated active library scan runs");
    }

    let websocket_manager = Arc::new(websocket::ConnectionManager::new());

    let auth_crypto = Arc::new(
        AuthCrypto::new(
            config.auth.password_pepper.as_bytes(),
            config.auth.token_key.as_bytes(),
        )
        .context("failed to initialize authentication crypto helpers")?,
    );

    let user_auth_repository: Arc<dyn UserAuthenticationRepository> =
        Arc::new(PostgresUserAuthRepository::new(postgres_pool.clone()));
    let device_sessions: Arc<dyn DeviceSessionRepository> =
        Arc::new(PostgresDeviceSessionRepository::new(
            postgres_pool.clone(),
            auth_crypto.clone(),
        ));
    let refresh_tokens: Arc<dyn RefreshTokenRepository> =
        Arc::new(PostgresRefreshTokenRepository::new(postgres_pool.clone()));
    let auth_revocations = ferrex_core::domain::users::auth::domain::services::AuthRevocations::default();
    let auth_sessions: Arc<dyn AuthSessionRepository> = Arc::new(
        PostgresAuthSessionRepository::new(postgres_pool.clone())
            .with_revocations(auth_revocations.clone()),
    );
    let auth_event_repo: Arc<dyn AuthEventRepository> =
        Arc::new(PostgresAuthEventRepository::new(postgres_pool.clone()));
    let device_challenges: Arc<dyn DeviceChallengeRepository> = Arc::new(
        PostgresDeviceChallengeRepository::new(postgres_pool.clone()),
    );

    let auth_service = Arc::new(
        AuthenticationService::new(
            user_auth_repository.clone(),
            device_sessions.clone(),
            refresh_tokens.clone(),
            auth_sessions.clone(),
            auth_crypto.clone(),
        )
        .with_revocations(auth_revocations)
        .with_event_repository(auth_event_repo.clone())
        .with_challenge_repository(device_challenges.clone())
        .with_transaction_pool(postgres_pool.clone()),
    );

    let device_trust_service = Arc::new(DeviceTrustService::new(
        user_auth_repository.clone(),
        device_sessions.clone(),
        auth_event_repo.clone(),
        auth_sessions.clone(),
        refresh_tokens.clone(),
    ));

    let pin_management_service = Arc::new(PinManagementService::new(
        user_auth_repository.clone(),
        device_sessions.clone(),
        auth_event_repo.clone(),
        auth_crypto.clone(),
    ));

    let auth_facade = Arc::new(AuthApplicationFacade::new(
        auth_service.clone(),
        device_trust_service,
        pin_management_service,
        unit_of_work.clone(),
    ));

    let setup_claim_service = Arc::new(SetupClaimService::new(
        unit_of_work.setup_claims.clone(),
        auth_crypto.clone(),
    ));

    let intelligence_runtime = Arc::new(
        build_intelligence_run_manager(&config, unit_of_work.clone())
            .context("failed to initialize intelligence runtime")?,
    );
    let recovered_intelligence_runs = intelligence_runtime
        .recover_stale_runs()
        .await
        .context("failed to recover stale intelligence runs")?;
    if recovered_intelligence_runs.is_empty() {
        info!("intelligence runtime recovery found no stale runs");
    } else {
        info!(
            recovered_runs = recovered_intelligence_runs.len(),
            "marked stale intelligence runs terminal"
        );
    }

    let discovery_repository = ferrex_core::database::repositories::semantic_discovery::SemanticDiscoveryRepository::new(postgres_backend.pool().clone());
    discovery_repository
        .recover_stale()
        .await
        .context("failed to recover interrupted discovery proposals")?;
    let discovery_runtime = if config.intelligence.discovery.enabled {
        Some(Arc::new(build_discovery_run_manager(
            &config,
            unit_of_work.clone(),
        )?))
    } else {
        None
    };

    // Read the durable override before publishing any Discovery runtime to HTTP.
    let discovery_settings = ferrex_core::database::repositories::discovery_settings::DiscoveryModelSettingsRepository::new(postgres_backend.pool().clone())
        .get().await.context("failed to load durable Discovery model settings")?;
    if let (Some(runtime), Some(value)) =
        (&discovery_runtime, &discovery_settings.model_override)
    {
        let prepared = runtime
            .prepare_discovery_model_settings(Some(value))
            .context("failed to restore durable Discovery model settings")?;
        // Previously validated configuration restores without an external request.
        runtime.apply_discovery_model_settings(prepared);
    }

    let local_discovery_runtime =
        build_local_discovery_run_manager(&config, unit_of_work.clone())?
            .map(Arc::new);
    let admin_sessions = Arc::new(Mutex::new(HashMap::new()));
    let app_context = Arc::new(AppContext::new(
        Arc::clone(&config),
        unit_of_work,
        postgres_backend,
        scan_control,
        Arc::clone(&thumbnail_service),
        Arc::clone(&image_service),
        Arc::clone(&websocket_manager),
        Arc::clone(&auth_facade),
        auth_crypto,
        setup_claim_service,
        Some(intelligence_runtime),
        with_cache,
        #[cfg(feature = "demo")]
        demo_coordinator,
    ));

    let state = AppState::new(
        Arc::clone(&app_context),
        admin_sessions,
        Arc::new(SeriesBundlesCache::new()),
        Arc::new(MovieBatchesCache::new()),
    )
    .with_discovery_runtime(discovery_runtime)
    .with_local_discovery_runtime(local_discovery_runtime)
    .with_discovery_tmdb(tmdb_provider.clone());

    ferrex_server::handlers::live_collections::spawn_live_refresh_worker(
        state.clone(),
    );

    Ok(ResourceBootstrap {
        context: app_context,
        state,
    })
}

fn build_local_discovery_run_manager(
    config: &Config,
    unit_of_work: Arc<AppUnitOfWork>,
) -> anyhow::Result<Option<IntelligenceRunManager>> {
    use ferrex_core::infra::intelligence::is_local_discovery_endpoint;
    let runtime = &config.intelligence;
    if !runtime.enabled
        || !is_local_discovery_endpoint(&runtime.provider.base_url)
    {
        return Ok(None);
    }
    let model = runtime
        .provider
        .model
        .clone()
        .filter(|value| !value.trim().is_empty());
    if model.is_none() {
        return Ok(None);
    }
    let provider_config = OpenAiCompatibleProviderConfig {
        provider_name: "local-discovery-comparison".into(),
        base_url: runtime.provider.base_url.clone(),
        api_key: runtime.provider.api_key.clone(),
        default_model: model.clone(),
        request_timeout: Duration::from_secs(60),
        max_retries: 0,
        max_output_bytes: 32 * 1024,
        prefer_native_tools: false,
    };
    let manager_config = IntelligenceRunManagerConfig {
        enabled: true,
        provider_name: provider_config.provider_name.clone(),
        default_model: model,
        model_timeout: Duration::from_secs(60),
        total_timeout: Duration::from_secs(180),
        per_user_concurrency: 1,
        max_malformed_retries: 1,
        max_steps: 1,
        max_tool_calls: 0,
        max_output_bytes: 32 * 1024,
        ..Default::default()
    };
    Ok(Some(IntelligenceRunManager::from_repositories(
        manager_config,
        unit_of_work.intelligence.clone(),
        unit_of_work.query.clone(),
        Arc::new(OpenAiCompatibleProvider::new(provider_config)?),
    )))
}

fn build_intelligence_run_manager(
    config: &Config,
    unit_of_work: Arc<AppUnitOfWork>,
) -> anyhow::Result<IntelligenceRunManager> {
    let runtime = &config.intelligence;
    let limits = &runtime.limits;
    let provider_defaults = OpenAiCompatibleProviderConfig::default();
    let provider_config = OpenAiCompatibleProviderConfig {
        base_url: runtime.provider.base_url.clone(),
        api_key: runtime.provider.api_key.clone(),
        default_model: runtime.provider.model.clone(),
        request_timeout: limits.model_timeout,
        max_retries: runtime.retry.max_retries,
        max_output_bytes: limits.max_output_bytes,
        ..provider_defaults
    };
    let manager_config = IntelligenceRunManagerConfig {
        enabled: runtime.enabled,
        provider_name: provider_config.provider_name.clone(),
        default_model: provider_config.default_model.clone(),
        model_timeout: limits.model_timeout,
        tool_timeout: limits.tool_timeout,
        total_timeout: limits.total_timeout,
        max_steps: limits.max_steps,
        max_tool_calls: limits.max_tool_calls,
        per_user_concurrency: limits.per_user_concurrency,
        max_malformed_retries: runtime.retry.max_retries,
        max_output_bytes: limits.max_output_bytes,
        max_tool_result_bytes: limits.max_tool_result_bytes,
    };
    let provider: Arc<dyn IntelligenceModelProvider> = Arc::new(
        OpenAiCompatibleProvider::new(provider_config)
            .context("failed to initialize OpenAI-compatible provider")?,
    );

    Ok(IntelligenceRunManager::from_repositories(
        manager_config,
        unit_of_work.intelligence.clone(),
        unit_of_work.query.clone(),
        provider,
    ))
}

/// Explicit opt-in; these settings never replace the existing local runtime.
fn build_discovery_run_manager(
    config: &Config,
    unit_of_work: Arc<AppUnitOfWork>,
) -> anyhow::Result<IntelligenceRunManager> {
    use ferrex_core::infra::intelligence::DiscoveryReliabilityProvider;
    let model = DiscoveryReliabilityProvider::configured_stage("PLANNING")
        .context("invalid Discovery planning configuration")?
        .model;
    let key = config.intelligence.discovery.api_key.clone().filter(|key| !key.trim().is_empty()).context("FERREX_DISCOVERY_ENABLED requires FERREX_DISCOVERY_API_KEY or FERREX_DISCOVERY_API_KEY_FILE")?;
    let provider_config = OpenAiCompatibleProviderConfig {
        base_url: "https://openrouter.ai/api/v1".into(),
        api_key: Some(key),
        default_model: Some(model.clone()),
        provider_name: "openrouter".into(),
        request_timeout: Duration::from_secs(60),
        max_retries: 0,
        max_output_bytes: 32 * 1024,
        ..Default::default()
    };
    let provider: Arc<dyn IntelligenceModelProvider> = Arc::new(
        OpenAiCompatibleProvider::new(provider_config)
            .context("failed to initialize Discovery provider")?,
    );
    let manager_config = IntelligenceRunManagerConfig {
        enabled: true,
        provider_name: "openrouter".into(),
        default_model: Some(model.clone()),
        model_timeout: Duration::from_secs(60),
        total_timeout: Duration::from_secs(180),
        tool_timeout: Duration::from_secs(5),
        max_steps: 2,
        max_tool_calls: 0,
        per_user_concurrency: 1,
        max_malformed_retries: 1,
        max_output_bytes: 32 * 1024,
        max_tool_result_bytes: 64 * 1024,
    };
    Ok(IntelligenceRunManager::from_repositories(
        manager_config,
        unit_of_work.intelligence.clone(),
        unit_of_work.query.clone(),
        provider,
    ))
}

#[derive(Debug, Default, Clone)]
struct ResolvedTlsPaths {
    cert: Option<PathBuf>,
    key: Option<PathBuf>,
}

impl ResolvedTlsPaths {
    fn terminates_here(&self) -> bool {
        self.cert.is_some() && self.key.is_some()
    }
}

fn resolve_tls_paths(args: &ServeArgs) -> ResolvedTlsPaths {
    let cert = args
        .cert
        .clone()
        .or_else(|| std::env::var("TLS_CERT_PATH").ok().map(PathBuf::from));
    let key = args
        .key
        .clone()
        .or_else(|| std::env::var("TLS_KEY_PATH").ok().map(PathBuf::from));

    ResolvedTlsPaths { cert, key }
}

fn determine_server_mode(
    addr: SocketAddr,
    tls: &ResolvedTlsPaths,
    args: &ServeArgs,
) -> ServerMode {
    match (&tls.cert, &tls.key) {
        (Some(cert_path), Some(key_path)) => ServerMode::Https {
            addr,
            tls: TlsCertConfig {
                cert_path: cert_path.clone(),
                key_path: key_path.clone(),
                // TLS config from CLI/env; default to TLS 1.3 for stronger security
                min_tls_version: args
                    .tls_min_version
                    .clone()
                    .unwrap_or_else(|| "1.3".to_string()),
                cipher_suites: args
                    .tls_cipher_suites
                    .clone()
                    .map(parse_cipher_suites)
                    .unwrap_or_default(),
                ..Default::default()
            },
        },
        _ => ServerMode::Http { addr },
    }
}

#[derive(Debug)]
enum ServerMode {
    Https {
        addr: SocketAddr,
        tls: TlsCertConfig,
    },
    Http {
        addr: SocketAddr,
    },
}

struct ServerSetup {
    router: Router,
    mode: ServerMode,
}

async fn build_server_setup(
    state: AppState,
    config: Arc<Config>,
    args: &ServeArgs,
) -> anyhow::Result<ServerSetup> {
    let addr = tokio::net::lookup_host((
        config.server.host.as_str(),
        config.server.port,
    ))
    .await
    .context("failed to resolve configured server host")?
    .next()
    .context("configured server host has no socket address")?;
    let tls = resolve_tls_paths(args);
    let router = create_app(state, tls.terminates_here());
    let mode = determine_server_mode(addr, &tls, args);

    Ok(ServerSetup { router, mode })
}

async fn run_server(args: ServeArgs) -> anyhow::Result<()> {
    run_server_with_hooks(args, &ProdStartupHooks).await
}

async fn run_server_with_hooks<H>(
    args: ServeArgs,
    hooks: &H,
) -> anyhow::Result<()>
where
    H: StartupHooks,
{
    let ConfigBootstrap {
        config,
        tmdb_provider,
        database_url,
        with_cache,
        #[cfg(feature = "demo")]
        demo_coordinator,
    } = load_runtime_config(&args).await?;

    let tuning_statements =
        resolve_postgres_tuning_statements(&database_url).await;

    let ResourceBootstrap { context, state } = wire_app_resources(
        Arc::clone(&config),
        &database_url,
        tuning_statements,
        tmdb_provider,
        with_cache,
        #[cfg(feature = "demo")]
        demo_coordinator.clone(),
    )
    .await?;

    if args.claim_reset {
        let setup_claim_service = context.setup_claim_service();
        let revoked = setup_claim_service
            .revoke_all(Some("operator reset"))
            .await
            .context("failed to revoke setup claim records")?;
        let purged = setup_claim_service
            .purge_stale(Utc::now())
            .await
            .context("failed to purge stale setup claim records")?;
        info!(revoked, purged, "setup claim records reset");
        return Ok(());
    }

    hooks
        .run(
            Arc::clone(&context),
            &state,
            #[cfg(feature = "demo")]
            demo_coordinator,
        )
        .await?;

    // Guard: when HTTPS is enforced in non-dev and TLS terminates at a reverse proxy,
    // TRUST_PROXY_HEADERS must be enabled to correctly detect client protocol.
    // Fail fast with actionable guidance to avoid silent insecure posture.
    let tls = resolve_tls_paths(&args);
    if config.security.enforce_https
        && !config.dev_mode
        && !tls.terminates_here()
        && !config.security.trust_proxy_headers
    {
        anyhow::bail!(
            "ENFORCE_HTTPS=true but TLS is not configured locally and TRUST_PROXY_HEADERS=false. \
            If TLS terminates at your reverse proxy, set TRUST_PROXY_HEADERS=true so the server can \
            honor X-Forwarded-Proto and enforce HTTPS correctly. Alternatively, configure TLS_CERT_PATH \
            and TLS_KEY_PATH to enable HTTPS directly."
        );
    }

    let shutdown = context.shutdown_token();
    let mut catalog_worker = ferrex_server::infra::catalog_projection::CatalogProjectionWorker::spawn_with_cancellation(
        context.postgres().pool().clone(), shutdown.child_token());
    let remote = context.remote();
    let remote_shutdown = shutdown.clone();
    tokio::spawn(async move {
        remote_shutdown.cancelled().await;
        remote.shutdown();
    });
    let signal_token = shutdown.clone();
    let signal_task = tokio::spawn(async move {
        shutdown_signal().await;
        info!(phase = "signal", "server shutdown requested");
        signal_token.cancel();
    });
    let ServerSetup { router, mode } =
        build_server_setup(state, Arc::clone(&config), &args).await?;
    let result: anyhow::Result<()> = async {
        let handle = axum_server::Handle::new();
        let make_service =
            router.into_make_service_with_connect_info::<SocketAddr>();
        match mode {
            ServerMode::Https { addr, tls } => {
                info!("TLS enabled - starting HTTPS server on {addr}");
                let rustls_config = create_tls_acceptor(tls).await?;
                ferrex_server::infra::lifecycle::serve_with_shutdown(
                    axum_server::bind_rustls(addr, rustls_config)
                        .handle(handle.clone())
                        .serve(make_service),
                    handle,
                    shutdown.clone(),
                    Duration::from_secs(5),
                )
                .await?;
            }
            ServerMode::Http { addr } => {
                info!("Starting Ferrex Media Server (HTTP) on {addr}");
                warn!(
                    "TLS is not configured. For WAN use, set TLS_CERT_PATH and TLS_KEY_PATH environment variables."
                );
                ferrex_server::infra::lifecycle::serve_with_shutdown(
                    axum_server::bind(addr)
                        .handle(handle.clone())
                        .serve(make_service),
                    handle,
                    shutdown.clone(),
                    Duration::from_secs(5),
                )
                .await?;
            }
        }
        Ok(())
    }
    .await;
    // Also cancel background ownership when binding or TLS setup fails.
    shutdown.cancel();
    let cleanup_started = std::time::Instant::now();
    info!(
        phase = "watchers_and_catalog",
        "server shutdown phase started"
    );
    let orchestrator = context.scan_control().orchestrator();
    tokio::join!(
        orchestrator.shutdown_filesystem_watchers(),
        catalog_worker.shutdown()
    );
    info!(
        phase = "watchers_and_catalog",
        elapsed_ms = cleanup_started.elapsed().as_millis() as u64,
        watcher_owners =
            ferrex_core::domain::scan::fs_watch::pending_watch_io(),
        "server shutdown async owners joined"
    );
    signal_task.abort();
    let _ = signal_task.await;
    result
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut terminate = tokio::signal::unix::signal(
            tokio::signal::unix::SignalKind::terminate(),
        )
        .expect("install SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = terminate.recv() => {},
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

async fn resolve_postgres_tuning_statements(
    database_url: &str,
) -> Option<Vec<String>> {
    if std::env::var("FERREX_POSTGRES_AUTO_TUNE")
        .ok()
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("false"))
    {
        info!("Postgres auto-tuning disabled");
        return None;
    }

    let connect_options = match PgConnectOptions::from_str(database_url) {
        Ok(options) => options,
        Err(error) => {
            warn!(
                error = %error,
                "Failed to parse database URL for postgres auto-tuning, proceeding without"
            );
            return None;
        }
    };

    let temp_pool = match sqlx::PgPool::connect_with(connect_options).await {
        Ok(pool) => pool,
        Err(error) => {
            warn!(
                error = %error,
                "Failed to establish postgres auto-tuning probe connection, proceeding without"
            );
            return None;
        }
    };

    let detected_params = match postgres_tuning::detect_raw(&temp_pool).await {
        Ok(params) => params,
        Err(error) => {
            warn!(
                error = %error,
                "Failed to detect postgres tuning inputs, proceeding without"
            );
            temp_pool.close().await;
            return None;
        }
    };

    let mut tuning_params = postgres_tuning::compute_tuning(
        detected_params.shared_buffers_bytes,
        detected_params.max_connections,
    );
    if let Err(error) = postgres_tuning::apply_env_overrides(&mut tuning_params)
    {
        warn!(
            error = %error,
            "Failed to resolve postgres auto-tuning overrides, proceeding without"
        );
        temp_pool.close().await;
        return None;
    }

    if let Ok(admin_database_url) = std::env::var("DATABASE_URL_ADMIN") {
        match PgConnectOptions::from_str(&admin_database_url) {
            Ok(admin_connect_options) => {
                match sqlx::PgPool::connect_with(admin_connect_options).await {
                    Ok(admin_pool) => {
                        let admin_params =
                            postgres_tuning::compute_admin_tuning(
                                detected_params.shared_buffers_bytes,
                                detected_params.max_connections,
                            );

                        if let Err(error) = postgres_tuning::apply_admin_tuning(
                            &admin_pool,
                            &admin_params,
                        )
                        .await
                        {
                            warn!(
                                error = %error,
                                "Failed to apply postgres admin tuning, proceeding without admin tuning"
                            );
                        } else {
                            info!(
                                checkpoint_completion_target = admin_params.checkpoint_completion_target,
                                wal_compression = if admin_params.wal_compression { "on" } else { "off" },
                                max_parallel_workers = admin_params.max_parallel_workers,
                                checkpoint_timeout = admin_params.checkpoint_timeout,
                                min_wal_size = %postgres_tuning::format_bytes_as_pg(admin_params.min_wal_size_bytes),
                                max_wal_size = %postgres_tuning::format_bytes_as_pg(admin_params.max_wal_size_bytes),
                                "Postgres admin tuning applied"
                            );
                        }

                        admin_pool.close().await;
                    }
                    Err(error) => {
                        warn!(
                            error = %error,
                            "Failed to establish postgres admin tuning connection, proceeding without admin tuning"
                        );
                    }
                }
            }
            Err(error) => {
                warn!(
                    error = %error,
                    "Failed to parse DATABASE_URL_ADMIN for postgres admin tuning, proceeding without admin tuning"
                );
            }
        }
    }

    temp_pool.close().await;

    info!(
        work_mem = %postgres_tuning::format_bytes_as_pg(tuning_params.work_mem_bytes),
        effective_cache_size = %postgres_tuning::format_bytes_as_pg(tuning_params.effective_cache_size_bytes),
        maintenance_work_mem = %postgres_tuning::format_bytes_as_pg(tuning_params.maintenance_work_mem_bytes),
        random_page_cost = tuning_params.random_page_cost,
        effective_io_concurrency = tuning_params.effective_io_concurrency,
        default_statistics_target = tuning_params.default_statistics_target,
        max_parallel_workers_per_gather = tuning_params.max_parallel_workers_per_gather,
        "Postgres auto-tuning applied"
    );
    Some(postgres_tuning::build_set_statements(&tuning_params))
}

// Parse a comma-separated list of cipher suite names into Vec<String>
fn parse_cipher_suites(s: String) -> Vec<String> {
    s.split(',')
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

pub fn create_app(state: AppState, https_terminates_here: bool) -> Router {
    // Create versioned API routes
    let versioned_api = routes::create_api_router(state.clone());

    // Global rate limiting layer using MatchedPath classification
    let rate_limit_layer = {
        use axum::extract::{ConnectInfo, MatchedPath};
        use axum::http::header::{HeaderName, HeaderValue, RETRY_AFTER};
        use ferrex_core::api::routes::v1;
        use ferrex_core::domain::users::auth::rate_limit::RateLimitKey;
        use ferrex_server::infra::middleware::create_rate_limiter;
        use std::net::SocketAddr;
        use std::time::{SystemTime, UNIX_EPOCH};

        let config = state.config_handle();

        match (config.rate_limiter.as_ref(), config.redis.as_ref()) {
            (Some(settings), Some(redis)) => {
                let configured_limits = settings.config.endpoint_limits.clone();
                match create_rate_limiter(&redis.url, settings.config.clone()) {
                    Ok(limiter) => {
                        let limiter = limiter.clone();
                        Some(axum::middleware::from_fn(move |req: Request<Body>, next: axum::middleware::Next| {
                            let limiter = limiter.clone();
                            let configured_limits = configured_limits.clone();
                            async move {
                                let matched = req
                                    .extensions()
                                    .get::<MatchedPath>()
                                    .map(|m: &MatchedPath| m.as_str().to_string());
                                let limits = configured_limits.clone();
                                let rule_opt = matched.as_deref().and_then(|p| {
                                    if p == v1::auth::LOGIN || p == v1::auth::device::LOGIN { Some(limits.login) } else if p == v1::auth::REGISTER { Some(limits.register) } else if p == v1::auth::REFRESH { Some(limits.token_refresh) } else if p == v1::auth::device::PIN_LOGIN || p == v1::auth::device::PIN_CHALLENGE { Some(limits.pin_auth) } else if p == v1::setup::CLAIM_START { Some(limits.setup_start) } else if p == v1::setup::CLAIM_CONFIRM { Some(limits.setup_confirm) } else if p == v1::setup::CREATE_ADMIN { Some(limits.setup_create_admin) } else { None }
                                });

                                let Some(rule) = rule_opt else { return Ok::<_, StatusCode>(next.run(req).await); };

                                let mut key = None;
                                if let Some(dev_id) = req.headers().get("X-Device-ID").and_then(|v| v.to_str().ok()).and_then(|s| Uuid::parse_str(s).ok()) {
                                    key = Some(RateLimitKey::DeviceId(dev_id));
                                }
                                if key.is_none() {
                                    if let Some(ConnectInfo(addr)) = req.extensions().get::<ConnectInfo<SocketAddr>>() {
                                        key = Some(RateLimitKey::IpAddress(addr.ip().to_string()));
                                    } else if let Some(forwarded) = req.headers().get("X-Forwarded-For").and_then(|v| v.to_str().ok()).and_then(|s| s.split(',').next()) {
                                        key = Some(RateLimitKey::IpAddress(forwarded.trim().to_string()));
                                    }
                                }
                                let key = key.unwrap_or_else(|| RateLimitKey::Custom("unknown".to_string()));

                                match limiter.check_and_update(&key, &rule).await {
                                    Ok(decision) if decision.allowed => {
                                        let mut response = next.run(req).await;
                                        let headers = response.headers_mut();
                                        headers.insert(HeaderName::from_static("x-ratelimit-limit"), HeaderValue::from_str(&decision.limit.to_string()).unwrap_or(HeaderValue::from_static("0")));
                                        headers.insert(HeaderName::from_static("x-ratelimit-remaining"), HeaderValue::from_str(&decision.limit.saturating_sub(decision.current_count).to_string()).unwrap_or(HeaderValue::from_static("0")));
                                        let reset = SystemTime::now().checked_add(decision.reset_after).unwrap_or(SystemTime::now()).duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
                                        headers.insert(HeaderName::from_static("x-ratelimit-reset"), HeaderValue::from_str(&reset.to_string()).unwrap_or(HeaderValue::from_static("0")));
                                        Ok::<_, StatusCode>(response)
                                    }
                                    Ok(_) => {
                                        let response = Response::builder().status(StatusCode::TOO_MANY_REQUESTS).body(Body::empty()).unwrap();
                                        Ok::<_, StatusCode>(response)
                                    }
                                    Err(ferrex_core::domain::users::auth::rate_limit::RateLimitError::RateLimitExceeded { retry_after, .. }) => {
                                        let response = Response::builder()
                                            .status(StatusCode::TOO_MANY_REQUESTS)
                                            .header(RETRY_AFTER, HeaderValue::from_str(&retry_after.as_secs().to_string()).unwrap_or(HeaderValue::from_static("60")))
                                            .body(Body::empty())
                                            .unwrap();
                                        Ok::<_, StatusCode>(response)
                                    }
                                    Err(_) => Ok::<_, StatusCode>(next.run(req).await),
                                }
                            }
                        }))
                    }
                    Err(_) => None,
                }
            }
            _ => None,
        }
    };

    // Build CORS layer (permissive in dev, allow-list in prod)
    let cors_layer = if state.config().dev_mode {
        CorsLayer::permissive()
    } else {
        let origins: Vec<axum::http::HeaderValue> = state
            .config()
            .cors
            .allowed_origins
            .iter()
            .filter_map(|s| axum::http::HeaderValue::from_str(s).ok())
            .collect();
        let allow_origin = if origins.is_empty() {
            AllowOrigin::any()
        } else {
            AllowOrigin::list(origins)
        };

        let methods: Vec<Method> = state
            .config()
            .cors
            .allowed_methods
            .iter()
            .map(|m| {
                Method::from_bytes(m.as_bytes())
                    .expect("CORS methods validated during config load")
            })
            .collect();
        let allow_methods = AllowMethods::list(methods);

        let headers: Vec<axum::http::HeaderName> = state
            .config()
            .cors
            .allowed_headers
            .iter()
            .map(|h| {
                axum::http::HeaderName::from_bytes(h.as_bytes())
                    .expect("CORS headers validated during config load")
            })
            .collect();
        let allow_headers = AllowHeaders::list(headers);

        let mut layer = CorsLayer::new()
            .allow_origin(allow_origin)
            .allow_methods(allow_methods)
            .allow_headers(allow_headers);

        if state.config().cors.allow_credentials {
            layer = layer.allow_credentials(true);
        }

        layer
    };

    let hsts_header_value = build_hsts_header(&state.config().security.hsts);
    let trust_proxy_for_hsts = state.config().security.trust_proxy_headers;
    let hsts_layer = axum::middleware::from_fn(
        move |req: Request<Body>, next: axum::middleware::Next| {
            let header_value = hsts_header_value.clone();
            async move {
                use axum::http::header;

                // The rustls listener is the only one when TLS terminates
                // here, and HTTP/1.1 origin-form URIs carry no scheme.
                let is_https = if https_terminates_here {
                    true
                } else if trust_proxy_for_hsts {
                    req.headers()
                        .get("x-forwarded-proto")
                        .and_then(|v| v.to_str().ok())
                        .map(|v| v.eq_ignore_ascii_case("https"))
                        .unwrap_or(false)
                } else {
                    req.uri()
                        .scheme()
                        .map(|s| s.as_str().eq_ignore_ascii_case("https"))
                        .unwrap_or(false)
                };

                let mut response: Response<Body> = next.run(req).await;
                if is_https && let Some(value) = &header_value {
                    response.headers_mut().insert(
                        header::STRICT_TRANSPORT_SECURITY,
                        value.clone(),
                    );
                }

                Ok::<Response<Body>, std::convert::Infallible>(response)
            }
        },
    );

    // Public routes
    let mut app = Router::new()
        .route("/ping", get(ping_handler))
        .route("/health", get(health_handler))
        // Add versioned API routes
        .merge(versioned_api)
        // Add middleware layers in correct order (outer to inner):
        // 1. CORS (outermost)
        .layer(cors_layer)
        // 2. Tracing
        .layer(TraceLayer::new_for_http())
        // 3. HSTS header for HTTPS responses only
        .layer(hsts_layer)
        // 3. HTTPS enforcement (redirects before processing) when requested
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            move |State(app_state): State<AppState>,
                  req: Request<Body>,
                  next: axum::middleware::Next| async move {
                use axum::http::header;
                use std::convert::Infallible;

                let enforce_https = app_state.config().security.enforce_https && !app_state.config().dev_mode;

                if !enforce_https || https_terminates_here {
                    return Ok::<_, Infallible>(next.run(req).await);
                }

                // Check if request is HTTPS
                let trust_proxy = app_state.config().security.trust_proxy_headers;

                let is_https = if trust_proxy {
                    req.headers()
                        .get("x-forwarded-proto")
                        .and_then(|v| v.to_str().ok())
                        .map(|v| v.eq_ignore_ascii_case("https"))
                        .unwrap_or(false)
                } else {
                    req.uri()
                        .scheme()
                        .map(|s| s.as_str().eq_ignore_ascii_case("https"))
                        .unwrap_or(false)
                };

                if !is_https {
                    // Build HTTPS URL
                    let uri = req.uri();
                    let host = req
                        .headers()
                        .get(header::HOST)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("localhost");

                    let https_url = format!(
                        "https://{}{}{}",
                        host,
                        uri.path(),
                        uri.query().map(|q| format!("?{}", q)).unwrap_or_default()
                    );

                    return Ok::<_, Infallible>(
                        Response::builder()
                            .status(StatusCode::MOVED_PERMANENTLY)
                            .header(header::LOCATION, https_url)
                            .body(Body::empty())
                            .unwrap(),
                    );
                }

                // Pass through HTTPS requests
                Ok::<_, Infallible>(next.run(req).await)
            },
        ))
        // 4. Rate limiting (before auth to protect auth endpoints)
        ;

    if let Some(layer) = rate_limit_layer {
        app = app.layer(layer);
    }

    app.with_state(state)
}

/// The release version the landing queue assigned, set by the package wrapper; the crate
/// version for builds outside the release tooling.
fn release_version() -> String {
    std::env::var("FERREX_VERSION")
        .ok()
        .filter(|version| !version.is_empty() && version != "unversioned")
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

/// The exact commit, set by the package wrapper at run time so the binary stays the same
/// across landings; "unknown" in development builds.
fn release_revision() -> String {
    std::env::var("FERREX_BUILD_REVISION")
        .ok()
        .filter(|revision| !revision.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

async fn ping_handler() -> Result<Json<Value>, StatusCode> {
    info!("Ping endpoint called");
    Ok(Json(json!({
        "status": "ok",
        "message": "Rusty Media Server is running",
        "timestamp": chrono::Utc::now().to_rfc3339(),
        "version": release_version()
    })))
}

async fn health_handler(
    State(state): State<AppState>,
) -> Result<Json<Value>, StatusCode> {
    let mut health_status = json!({
        "status": "healthy",
        "timestamp": chrono::Utc::now().to_rfc3339(),
        "version": release_version(),
        "revision": release_revision(),
        "checks": {}
    });

    // Check database connectivity
    let mut is_unhealthy = false;

    match state
        .unit_of_work()
        .media_files_read
        .stats(MediaFileFilter::default())
        .await
    {
        Ok(stats) => {
            health_status["checks"]["database"] = json!({
                "status": "healthy",
                "total_files": stats.total_files,
                "total_size": stats.total_size
            });
        }
        Err(e) => {
            health_status["checks"]["database"] = json!({
                "status": "unhealthy",
                "error": e.to_string()
            });
            is_unhealthy = true;
        }
    }

    // Check cache if available
    if state.cache_enabled() {
        health_status["checks"]["cache"] = json!({
            "status": "healthy",
            "type": "redis"
        });
    }

    // Check disk space for cache directories
    health_status["checks"]["cache_directories"] = json!({
        "status": "healthy",
        "image_cache": state.config().image_cache_dir().exists(),
        "thumbnail_cache": state.config().thumbnail_cache_dir().exists(),
        "transcode_cache": state.config().transcode_cache_dir().exists()
    });

    if is_unhealthy {
        health_status["status"] = json!("unhealthy");
        Err(StatusCode::SERVICE_UNAVAILABLE)
    } else {
        Ok(Json(health_status))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ResolvedTlsPaths, ServeArgs, ServerMode, determine_server_mode,
        resolve_tls_paths,
    };
    use std::{ffi::OsString, path::PathBuf};

    struct EnvVarGuard {
        key: &'static str,
        previous: Option<OsString>,
    }

    impl EnvVarGuard {
        fn unset(key: &'static str) -> Self {
            let previous = std::env::var_os(key);
            // SAFETY: tests run in isolation and restore previous environment state on drop.
            unsafe {
                std::env::remove_var(key);
            }
            Self { key, previous }
        }

        fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
            let previous = std::env::var_os(key);
            // SAFETY: tests run in isolation and restore previous environment state on drop.
            unsafe {
                std::env::set_var(key, value);
            }
            Self { key, previous }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            // SAFETY: we reinstate the environment variable to its prior state.
            unsafe {
                match &self.previous {
                    Some(prev) => std::env::set_var(self.key, prev),
                    None => std::env::remove_var(self.key),
                }
            }
        }
    }

    fn sample_args() -> ServeArgs {
        ServeArgs {
            cert: None,
            key: None,
            port: None,
            host: None,
            claim_reset: false,
            #[cfg(feature = "demo")]
            demo: false,
            tls_min_version: Some("1.3".to_string()),
            tls_cipher_suites: None,
        }
    }

    #[test]
    fn resolve_tls_prefers_args_over_env() {
        let _cert_clear = EnvVarGuard::unset("TLS_CERT_PATH");
        let _key_clear = EnvVarGuard::unset("TLS_KEY_PATH");

        let mut args = sample_args();
        args.cert = Some(PathBuf::from("cert-from-args.pem"));
        args.key = Some(PathBuf::from("key-from-args.pem"));

        let _cert_scope = EnvVarGuard::set("TLS_CERT_PATH", "env-cert.pem");
        let _key_scope = EnvVarGuard::set("TLS_KEY_PATH", "env-key.pem");

        let resolved = resolve_tls_paths(&args);
        assert_eq!(resolved.cert, Some(PathBuf::from("cert-from-args.pem")));
        assert_eq!(resolved.key, Some(PathBuf::from("key-from-args.pem")));
    }

    #[test]
    fn determine_server_mode_returns_https_when_paths_present() {
        let tls = ResolvedTlsPaths {
            cert: Some(PathBuf::from("cert.pem")),
            key: Some(PathBuf::from("key.pem")),
        };

        match determine_server_mode(
            "[::1]:9443".parse::<std::net::SocketAddr>().unwrap(),
            &tls,
            &ServeArgs {
                cert: None,
                key: None,
                port: None,
                host: None,
                tls_min_version: Some("1.3".to_string()),
                tls_cipher_suites: None,
                claim_reset: false,
                #[cfg(feature = "demo")]
                demo: false,
            },
        ) {
            ServerMode::Https { addr, tls } => {
                assert_eq!(
                    addr,
                    "[::1]:9443".parse::<std::net::SocketAddr>().unwrap()
                );
                assert_eq!(tls.cert_path, PathBuf::from("cert.pem"));
                assert_eq!(tls.key_path, PathBuf::from("key.pem"));
            }
            other => panic!("expected HTTPS mode, got {other:?}"),
        }
    }

    #[test]
    fn determine_server_mode_returns_http_when_missing_key() {
        let tls = ResolvedTlsPaths {
            cert: Some(PathBuf::from("cert.pem")),
            key: None,
        };

        match determine_server_mode(
            "127.0.0.1:8080".parse::<std::net::SocketAddr>().unwrap(),
            &tls,
            &ServeArgs {
                cert: None,
                key: None,
                port: None,
                host: None,
                tls_min_version: Some("1.3".to_string()),
                tls_cipher_suites: None,
                claim_reset: false,
                #[cfg(feature = "demo")]
                demo: false,
            },
        ) {
            ServerMode::Http { addr } => {
                assert_eq!(
                    addr,
                    "127.0.0.1:8080".parse::<std::net::SocketAddr>().unwrap()
                )
            }
            other => panic!("expected HTTP mode, got {other:?}"),
        }
    }
}
