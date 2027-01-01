//! # Ferrex Server
//!
//! High-performance media server.
//!
//! ## Overview
//!
//! Ferrex Server is a comprehensive media streaming solution that provides:
//!
//! - **Media Streaming**: Every film as it is, converted only for what a device cannot play
//! - **User Management**: Opaque session tokens with refresh rotation and device tracking
//! - **Watch Progress**: Automatic progress tracking and "continue watching" features
//! - **Synchronized Playback**: Real-time synchronized viewing sessions via WebSocket (Soon)
//! - **Library Management**: Automatic media scanning and metadata enrichment
//!
//! ## Architecture
//!
//! The server is built on Axum and uses:
//! - PostgreSQL for persistent storage
//! - FFmpeg to inspect and convert videos
//! - TMDB for metadata
// ```

use ferrex_core::{
    application::{
        intelligence_runtime::{
            IntelligenceRunManager, IntelligenceRunManagerConfig,
        },
        unit_of_work::AppUnitOfWork,
    },
    database::{PoolSize, PostgresDatabase, context::DatabaseContext},
    domain::{
        intelligence::IntelligenceModelProvider,
        users::auth::{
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
    infra::{
        app_context::AppContext,
        app_state::AppState,
        cache::{MovieBatchesCache, SeriesBundlesCache},
        config::{
            Config, ConfigLoad, ConfigLoader,
            loader::db_url::redact_database_url, store::Store,
        },
        database::{Database, OtherVersion, Who},
        keep::Keeper,
        orchestration::ScanOrchestrator,
        postgres_tuning,
        scan::scan_manager::ScanControlPlane,
        startup::{ProdStartupHooks, StartupHooks},
        stuck, websocket,
    },
};

#[cfg(feature = "demo")]
use ferrex_server::{db::derive_demo_database_url, demo::DemoCoordinator};

use ferrex_settings::{
    Settings,
    catalog::{database, metadata, network},
};

use anyhow::Context;
use axum::Router;
use chrono::Utc;
use clap::{Args as ClapArgs, Parser, Subcommand};
use ferrex_core::domain::scan::orchestration::LibraryActorConfig;
use ferrex_core::domain::setup::SetupClaimService;
use ferrex_server::handlers::users::auth::tls::{
    TlsCertConfig, create_tls_acceptor,
};
use ferrex_server::infra::http_app::create_app;
use ferrex_server::infra::thumbnail_service::ThumbnailService;
use sqlx::postgres::PgConnectOptions;
use std::{
    collections::HashMap, net::SocketAddr, path::PathBuf, str::FromStr,
    sync::Arc, time::Duration,
};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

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
    #[arg(long)]
    cert: Option<PathBuf>,

    /// Path to TLS private key file (PEM format)
    #[arg(long)]
    key: Option<PathBuf>,

    /// Server port (overrides config)
    #[arg(short, long)]
    port: Option<u16>,

    /// Server host (overrides config)
    #[arg(long)]
    host: Option<String>,

    /// Minimum TLS version to allow (e.g., 1.3 or 1.2). Defaults to 1.3.
    #[arg(long)]
    tls_min_version: Option<String>,

    /// Comma-separated TLS cipher suites to allow (TLS 1.3 names).
    /// Example: TLS13_AES_256_GCM_SHA384,TLS13_CHACHA20_POLY1305_SHA256
    #[arg(long)]
    tls_cipher_suites: Option<String>,

    /// Enable the versioned catalog on an isolated database with matching clients.
    /// Requires MEDIA_ROOT. Leave off for existing installations.
    #[arg(long)]
    catalog_rehearsal: bool,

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
    /// Export direct connection information without granting account access
    #[command(subcommand)]
    Direct(DirectCommand),
    #[command(subcommand)]
    Db(DbCommand),
    /// Copies of the database and the server's own files
    #[command(subcommand)]
    Backup(BackupCommand),
    /// Recover an account after loss of its authenticator and recovery codes.
    /// Signs out all devices and records the reset in People → Changes.
    #[command(name = "reset-2fa")]
    ResetAuthenticator { username: String },
    /// Ask the running server whether it is well. The exit code says it too
    Health,
}

#[derive(Debug, Subcommand)]
enum DirectCommand {
    /// Print a connection link using the configured public addresses and persisted key
    Descriptor,
    /// Export public discovery information; viewers still need their Ferrex account
    Share {
        #[arg(long, value_enum, default_value = "link")]
        format: DirectShareFormat,
    },
    /// Show configured access and the last private runtime report (no network probe)
    Status,
    /// Verify the pinned direct handshake from THIS machine, without signing in
    Probe { connection: String },
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum DirectShareFormat {
    Link,
    Code,
    Qr,
    Svg,
}

#[derive(Debug, Subcommand)]
enum BackupCommand {
    /// List all backups, the latest first
    List,
    /// Make a backup now
    Make,
    /// Restore a backup when the server starts the next time
    Restore {
        /// Its name in the list
        name: String,
    },
}

#[derive(Debug, Subcommand)]
enum DbCommand {
    /// Run database preflight checks (privileges + extensions) and exit
    Preflight,
    /// Apply database migrations and exit (runs preflight first)
    Migrate,
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    // Without a command, this is the server.
    #[cfg(target_os = "linux")]
    ferrexctl::container::enter(cli.command.is_none())?;
    ferrex_server::infra::lifecycle::run_with_bounded_runtime(
        async_main(cli),
        Duration::from_secs(1),
    )??;
    ferrex_server::infra::lifecycle::start_again_if_asked()
        .context("the server could not start again")
}

async fn async_main(Cli { command, serve }: Cli) -> anyhow::Result<()> {
    let Some(command) = command else {
        return run_server(serve).await;
    };
    let asked = asked_to_stop();
    tokio::select! {
        done = run_command(command, &serve) => done,
        // A database that it started for itself stops with it.
        () = asked.cancelled() => anyhow::bail!("stopped before it was done"),
    }
}

async fn run_command(
    command: Command,
    serve: &ServeArgs,
) -> anyhow::Result<()> {
    match command {
        Command::Direct(command) => run_direct_command(command).await,
        Command::Db(DbCommand::Preflight) => run_db_preflight(serve).await,
        Command::Db(DbCommand::Migrate) => run_db_migrate(serve).await,
        Command::Backup(command) => run_backup_command(serve, command).await,
        Command::ResetAuthenticator { username } => {
            reset_authenticator(serve, &username).await
        }
        Command::Health => ferrex_server::infra::health::ask(serve.port).await,
    }
}

async fn run_db_preflight(args: &ServeArgs) -> anyhow::Result<()> {
    let ConfigBootstrap {
        config, database, ..
    } = load_runtime_config(args, Who::Command).await?;
    let size = pool_size(&config);
    let pg = PostgresDatabase::new(database.address(), None, size)
        .await
        .context("failed to connect to PostgreSQL for preflight")?;
    pg.preflight_only()
        .await
        .context("database preflight failed")?;
    info!("Database preflight passed");
    pg.pool().close().await;
    database.stop().await;
    Ok(())
}

async fn run_db_migrate(args: &ServeArgs) -> anyhow::Result<()> {
    use ferrex_server::infra::backup;
    let ConfigBootstrap {
        config,
        settings,
        database,
        ..
    } = load_runtime_config(args, Who::Command).await?;
    let size = pool_size(&config);
    let pg = PostgresDatabase::new(database.address(), None, size)
        .await
        .context("failed to connect to PostgreSQL for migration")?;
    let restored =
        backup::before_start(pg.pool(), &settings, &config.auth).await?;
    pg.initialize_schema()
        .await
        .context("database migration failed")?;
    backup::tell(pg.pool(), restored).await;
    info!("Database migrations applied successfully");
    pg.pool().close().await;
    database.stop().await;
    Ok(())
}

async fn reset_authenticator(
    args: &ServeArgs,
    username: &str,
) -> anyhow::Result<()> {
    use ferrex_core::domain::users::auth::domain::services::create_authentication_service;

    let ConfigBootstrap {
        config,
        settings,
        database,
        ..
    } = load_runtime_config(args, Who::Command).await?;
    let pg =
        PostgresDatabase::new(database.address(), None, pool_size(&config))
            .await
            .context("failed to connect to PostgreSQL")?;
    let pool = pg.pool().clone();
    let crypto =
        ferrex_server::infra::keys::load(&pool, &config.auth, settings.home())
            .await?;
    let service = create_authentication_service(pool.clone(), Arc::new(crypto))
        .with_event_repository(Arc::new(PostgresAuthEventRepository::new(
            pool.clone(),
        )));
    let reset = service
        .reset_authenticator_from_command_line(username)
        .await;
    pool.close().await;
    database.stop().await;
    if reset? {
        println!(
            "Two-factor authentication reset. All sessions and device trust revoked."
        );
    } else {
        println!("This account has no authenticator. Nothing changed.");
    }
    Ok(())
}

async fn run_backup_command(
    args: &ServeArgs,
    command: BackupCommand,
) -> anyhow::Result<()> {
    use ferrex_console::backup::Why;
    use ferrex_core::domain::server_changes::{self, Change, Target};
    use ferrex_server::infra::{
        backup,
        config::{
            sources::EnvConfig,
            store::{self, Author},
        },
    };
    /// Who did it, for the record of changes.
    const COMMAND_LINE: &str = "The command line";
    let backups = backup::Backups::default();
    // Looking at files needs neither the database nor a log.
    let files = || Store::open(store::home());
    match command {
        BackupCommand::List => {
            for one in backups.view(&files()).list {
                let size = ferrex_settings::write_size(one.bytes >> 20 << 20);
                let note = one
                    .problem
                    .unwrap_or_else(|| format!("{}, {size}", one.why.title()));
                println!("{}  {}  {note}", one.name, one.made_at);
            }
        }
        BackupCommand::Make => {
            let ConfigBootstrap {
                config,
                settings,
                database,
                ..
            } = load_runtime_config(args, Who::Command).await?;
            let size = pool_size(&config);
            let pg = PostgresDatabase::new(database.address(), None, size)
                .await
                .context("failed to connect to PostgreSQL")?;
            let pool = pg.pool().clone();
            backups
                .make(pool.clone(), &settings, &config.auth, Why::Asked)
                .await?;
            let by = server_changes::Author {
                name: Some(COMMAND_LINE.into()),
                ..Default::default()
            };
            let (server, words) = (Target::server(), "Made a backup");
            let change = Change::new("backup.create", server, words);
            by.record(&pool, change)
                .await
                .context("the backup is made, but that is not on record")?;
            pool.close().await;
            database.stop().await;
        }
        BackupCommand::Restore { name } => {
            let by = Author {
                id: None,
                name: COMMAND_LINE.into(),
            };
            // The server reads the same file when it starts.
            ConfigLoader::new().load_env_file()?;
            let chosen = EnvConfig::gather().auth();
            backup::restore_next(&files(), &chosen, &name, by)?;
            println!(
                "Restart the server now. It backs up how it is, and then \
                 restores {name} before it starts."
            );
        }
    }
    Ok(())
}

fn pool_size(config: &Config) -> PoolSize {
    PoolSize {
        most: config.settings.get(&database::MOST_CONNECTIONS),
        kept: config.settings.get(&database::KEPT_CONNECTIONS),
    }
}

struct ConfigBootstrap {
    config: Arc<Config>,
    settings: Arc<Store>,
    tmdb_provider: Arc<TmdbApiProvider>,
    database: Database,
    #[cfg(feature = "demo")]
    demo_coordinator: Option<Arc<DemoCoordinator>>,
}

async fn load_runtime_config(
    args: &ServeArgs,
    who: Who,
) -> anyhow::Result<ConfigBootstrap> {
    let loader = ConfigLoader::new();
    // Whoever tries the demo may change everything there.
    #[cfg(feature = "demo")]
    let loader = if args.demo {
        let home = ferrex_server::infra::config::store::home();
        loader.with_home(home.join("demo"))
    } else {
        loader
    };
    let ConfigLoad {
        mut config,
        warnings,
        store,
    } = loader.load().context("failed to load configuration")?;
    let config_warnings = warnings;
    if args.catalog_rehearsal {
        #[cfg(feature = "demo")]
        anyhow::ensure!(
            !args.demo,
            "Catalog rehearsal is unavailable in demo mode"
        );
        anyhow::ensure!(
            config
                .media
                .root
                .as_deref()
                .is_some_and(|root| root.is_absolute() && root.is_dir()),
            "Catalog rehearsal needs an existing absolute MEDIA_ROOT directory",
        );
        config.media.catalog_rehearsal = true;
    }

    if let Some(port) = args.port {
        config.server.port = port;
    }
    if let Some(host) = args.host.clone() {
        config.server.host = host;
    }

    #[cfg(feature = "demo")]
    let mut demo_coordinator: Option<Arc<DemoCoordinator>> = None;

    ferrex_server::infra::log::start(&config.settings);
    ferrex_server::infra::log::keep::remember(store.home());
    info!(folder = %store.home().display(), "settings are kept here");

    if config.metadata.env_file_loaded {
        info!("loaded .env file");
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
    if config.media.catalog_rehearsal {
        warn!("Catalog rehearsal enabled for isolated clients");
    }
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

    let tmdb_provider = Arc::new(TmdbApiProvider::with(
        ferrex_server::infra::settings::metadata_choice(&config.settings),
    ));

    #[cfg(feature = "demo")]
    if args.demo {
        let coordinator =
            DemoCoordinator::bootstrap(&mut config, tmdb_provider.clone())
                .await?;
        demo_coordinator = Some(Arc::new(coordinator));
        info!("Demo mode enabled - synthetic media tree prepared");
    }

    #[allow(unused_mut)]
    let mut database = match Database::open(&config, store.home(), who).await {
        Ok(database) => database,
        Err(error) if who == Who::Server && error.is::<OtherVersion>() => {
            let server = &config.server;
            let why = error.to_string();
            match stuck::stay(&server.host, server.port, &why).await {}
        }
        Err(error) => return Err(error),
    };

    #[cfg(feature = "demo")]
    if demo_coordinator.is_some() {
        database.look_at(derive_demo_database_url(database.address())?);
    }

    config.database.primary_url = Some(database.address().to_owned());

    let config = Arc::new(config);

    Ok(ConfigBootstrap {
        config,
        settings: store,
        tmdb_provider,
        database,
        #[cfg(feature = "demo")]
        demo_coordinator,
    })
}

struct ResourceBootstrap {
    context: Arc<AppContext>,
    state: AppState,
    keeper: Option<Keeper>,
}

#[allow(clippy::too_many_arguments)]
async fn wire_app_resources(
    config: Arc<Config>,
    settings: Arc<Store>,
    database_url: &str,
    tuning_statements: Option<Vec<String>>,
    tmdb_provider: Arc<TmdbApiProvider>,
    #[cfg(feature = "demo")] demo_coordinator: Option<Arc<DemoCoordinator>>,
) -> anyhow::Result<ResourceBootstrap> {
    // Legacy collection helpers also run on background pool connections.
    // Leave the compatibility view closed unless this process serves Anime.
    let mut connection_settings = tuning_statements.unwrap_or_default();
    connection_settings.push(
        if ferrex_server::infra::config::catalog_features(&config).anime {
            "SET ferrex.catalog_anime = 'on'"
        } else {
            "SET ferrex.catalog_anime = 'off'"
        }
        .into(),
    );
    let db_context = match DatabaseContext::connect_postgres(
        database_url,
        Some(connection_settings),
        pool_size(&config),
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
                "Could not connect to {}",
                redact_database_url(database_url)
            );
            return Err(anyhow::anyhow!(
                "Database connection failed: {}",
                connect_error
            ));
        }
    };

    let postgres_backend = db_context.postgres();

    let restored = ferrex_server::infra::backup::before_start(
        postgres_backend.pool(),
        &settings,
        &config.auth,
    )
    .await?;
    match postgres_backend.initialize_schema().await {
        Ok(()) => {
            info!("Database schema initialized successfully");
            let pool = postgres_backend.pool();
            ferrex_server::infra::backup::tell(pool, restored).await;
        }
        Err(e) => {
            error!("Failed to initialize database schema: {}", e);
            return Err(anyhow::anyhow!("Database migration failed: {}", e));
        }
    }

    // Before anything reads the identity, the libraries or the accounts.
    let folder = Some(settings.home());
    // The demo's database must not take in or write over the real accounts.
    #[cfg(feature = "demo")]
    let folder = folder.filter(|_| demo_coordinator.is_none());
    let keeper = match folder {
        Some(folder) => {
            Some(Keeper::start(postgres_backend.pool(), folder).await)
        }
        None => None,
    };

    let unit_of_work = ferrex_server::infra::settings::with_sign_in_rules(
        &db_context.unit_of_work(),
        &settings,
    );
    let postgres_pool = postgres_backend.pool().clone();

    #[cfg(feature = "demo")]
    if let Some(coordinator) = demo_coordinator.as_ref() {
        let seeded = coordinator.sync_database(unit_of_work.clone()).await?;
        info!(
            demo_library_count = seeded.len(),
            "Demo libraries synchronised"
        );
    }

    if !tmdb_provider.is_configured() {
        warn!("There is no TMDB key, so titles get no artwork or details");
    }

    let thumbnail_service = Arc::new(
        ThumbnailService::new(
            config.cache_root().to_path_buf(),
            unit_of_work.media_files_read.clone(),
        )
        .expect("Failed to initialize thumbnail service"),
    );

    let downloads = config.settings.get(&metadata::ARTWORK_AT_ONCE);
    // Artwork may use a quarter of the database connections, so that
    // requests and scans always find one.
    let fills = downloads.min(pool_size(&config).most as usize / 4);
    let image_service = Arc::new(ImageService::new_with_concurrency(
        unit_of_work.media_files_read.clone(),
        unit_of_work.images.clone(),
        config.image_cache_dir().to_path_buf(),
        downloads,
        fills,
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
            )
            .with_ignored_path_patterns(config.scanner.ignored_path_patterns.clone()),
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

    #[cfg(feature = "demo")]
    let watch_catalog = demo_coordinator.is_none();
    #[cfg(not(feature = "demo"))]
    let watch_catalog = true;
    let features = ferrex_server::infra::config::catalog_features(&config);
    if watch_catalog
        && ferrex_server::infra::config::music_cover_archive(&config)
    {
        orchestrator.configure_music_cover_archive();
    }
    if watch_catalog && features.anime {
        orchestrator.actors().enable_anime_profiles(&unit_of_work);
        orchestrator.configure_anime_directory(tmdb_provider.clone());
    }
    if watch_catalog && features.any() {
        let tools = ferrex_core::domain::scan::catalog::MediaTools {
            ffmpeg: config.ffmpeg.ffmpeg_path.clone().into(),
            ffprobe: config.ffmpeg.ffprobe_path.clone().into(),
        };
        orchestrator.schedule_catalog(features, tools.clone());
        orchestrator
            .restore_catalog_watches(features, tools)
            .await
            .context("failed to restore catalog watches")?;
    }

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

    let auth_crypto = ferrex_server::infra::keys::load(
        &postgres_pool,
        &config.auth,
        settings.home(),
    );
    let auth_crypto = Arc::new(auth_crypto.await?);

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
        #[cfg(feature = "demo")]
        demo_coordinator,
    ));

    let state = AppState::new(
        Arc::clone(&app_context),
        settings,
        tmdb_provider.clone(),
        admin_sessions,
        Arc::new(SeriesBundlesCache::new()),
        Arc::new(MovieBatchesCache::new()),
    )
    .with_discovery_runtime(discovery_runtime)
    .with_local_discovery_runtime(local_discovery_runtime)
    .with_keeper(keeper.clone());
    ferrex_server::handlers::users::setup::announce_code(&state).await?;

    ferrex_server::handlers::live_collections::spawn_live_refresh_worker(
        state.clone(),
    );

    Ok(ResourceBootstrap {
        context: app_context,
        state,
        keeper,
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
    let local = ferrex_core::infra::intelligence::QwenDiscovery::configured();
    let name = if local { "qwen4" } else { "openrouter" };
    let model_timeout = if local {
        ferrex_core::infra::intelligence::QwenDiscovery::REQUEST_TIMEOUT
    } else {
        Duration::from_secs(60)
    };
    let api_key = if local {
        None
    } else {
        Some(config.intelligence.discovery.api_key.clone().filter(|key| !key.trim().is_empty()).context("FERREX_DISCOVERY_ENABLED requires FERREX_DISCOVERY_API_KEY or FERREX_DISCOVERY_API_KEY_FILE")?)
    };
    let provider_config = OpenAiCompatibleProviderConfig {
        base_url: if local {
            "http://localhost/v1"
        } else {
            "https://openrouter.ai/api/v1"
        }
        .into(),
        api_key,
        default_model: Some(model.clone()),
        provider_name: name.into(),
        request_timeout: model_timeout,
        max_retries: 0,
        max_output_bytes: 32 * 1024,
        ..Default::default()
    };
    let provider = if local {
        #[cfg(not(unix))]
        anyhow::bail!("Qwen discovery needs a Unix socket");
        #[cfg(unix)]
        OpenAiCompatibleProvider::on_socket(
            provider_config,
            ferrex_core::infra::intelligence::QwenDiscovery::socket_path()?,
        )
    } else {
        OpenAiCompatibleProvider::new(provider_config)
    }
    .context("failed to initialize Discovery provider")?;
    let provider: Arc<dyn IntelligenceModelProvider> = Arc::new(provider);
    let manager_config = IntelligenceRunManagerConfig {
        enabled: true,
        provider_name: name.into(),
        default_model: Some(model.clone()),
        model_timeout,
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

fn resolve_tls_paths(
    args: &ServeArgs,
    settings: &Settings,
) -> ResolvedTlsPaths {
    let chosen = |given: &Option<PathBuf>, key| {
        given.clone().or_else(|| settings.get(key))
    };
    ResolvedTlsPaths {
        cert: chosen(&args.cert, &network::CERTIFICATE),
        key: chosen(&args.key, &network::CERTIFICATE_KEY),
    }
}

fn determine_server_mode(
    addr: SocketAddr,
    tls: &ResolvedTlsPaths,
    args: &ServeArgs,
    settings: &Settings,
) -> ServerMode {
    match (&tls.cert, &tls.key) {
        (Some(cert_path), Some(key_path)) => ServerMode::Https {
            addr,
            tls: TlsCertConfig {
                cert_path: cert_path.clone(),
                key_path: key_path.clone(),
                min_tls_version: args
                    .tls_min_version
                    .clone()
                    .unwrap_or_else(|| settings.get(&network::OLDEST_TLS)),
                cipher_suites: args
                    .tls_cipher_suites
                    .clone()
                    .map(parse_cipher_suites)
                    .unwrap_or_else(|| settings.get(&network::TLS_CIPHERS)),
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
    let tls = resolve_tls_paths(args, &config.settings);
    let router = create_app(state, tls.terminates_here());
    let mode = determine_server_mode(addr, &tls, args, &config.settings);

    Ok(ServerSetup { router, mode })
}

async fn direct_identity() -> anyhow::Result<(
    ferrexctl::models::direct::DirectConfig,
    uuid::Uuid,
    ferrex_connect::SecretKey,
)> {
    // Export is a machine-readable command. Do not initialize server logging or
    // providers: stdout contains only the credential-free connection link.
    let ConfigLoad {
        config: loaded,
        store,
        ..
    } = ConfigLoader::new().load()?;
    let database = Database::open(&loaded, store.home(), Who::Command).await?;
    let config = &loaded.direct;
    let pool = sqlx::PgPool::connect(database.address()).await?;
    let server_id = sqlx::query_scalar!(
        "SELECT server_id FROM content_access_server WHERE singleton=true"
    )
    .fetch_one(&pool)
    .await?;
    let key = ferrex_server::infra::direct_identity::load(
        &config.key_file,
        store.home(),
        server_id,
    )?;
    pool.close().await;
    database.stop().await;
    Ok((config.clone(), server_id, key))
}

async fn run_direct_command(command: DirectCommand) -> anyhow::Result<()> {
    use ferrex_connect::discovery::{
        DirectoryClient, directory_base, unix_now,
    };
    use ferrex_server::infra::{
        direct_connect, direct_publication, direct_status,
    };
    if let DirectCommand::Probe { connection } = command {
        let began = std::time::Instant::now();
        let descriptor =
            ferrex_connect::discovery::resolve_connection_link(&connection)
                .await?;
        let link_ms = began.elapsed().as_millis();
        let server_id = descriptor.server_id;
        let relay_enabled = descriptor.relay_url.is_some();
        let bridge = ferrex_connect::Bridge::start(descriptor).await?;
        let dial = std::time::Instant::now();
        let result = bridge.connect().await;
        // Endpoint shutdown includes QUIC draining, which the viewer does
        // not wait for before using an authenticated route.
        let elapsed_ms = dial.elapsed().as_millis();
        let total_ms = began.elapsed().as_millis();
        let status = bridge.status();
        bridge.close().await;
        println!(
            "{}",
            serde_json::json!({
                "server_id": server_id,
                "status": status,
                "elapsed_ms": elapsed_ms,
                "link_ms": link_ms,
                "total_ms": total_ms,
                "observation": "from_this_machine",
                "relay_enabled": relay_enabled,
            })
        );
        return result.context(
            "The pinned server could not be reached from this machine",
        );
    }
    if matches!(command, DirectCommand::Status) {
        let config = ConfigLoader::new().load()?.config.direct;
        let report = direct_status::read_report(&config.key_file)?;
        let now = unix_now()?;
        let recent = report.as_ref().is_some_and(|r| {
            r.running
                && r.bind == config.bind
                && r.updated_at <= now.saturating_add(30)
                && now.saturating_sub(r.updated_at) <= 90
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "configured_enabled":config.enabled,"configured_bind":config.bind,"mapping_requested":config.map_port,
                "directory_url":config.directory_url,"relay_url":config.relay_url,"publication_enabled":config.publish,"recent_listener_report":recent,
                "last_report":report,"external_reachability":"unverified","next_step":"Run direct probe from the viewer's network to verify that path"
            }))?
        );
        return Ok(());
    }
    let (config, server_id, key) =
        tokio::time::timeout(Duration::from_secs(5), direct_identity())
            .await
            .context("Reading the server identity timed out")??;
    let descriptor = direct_connect::configured_descriptor(
        &config,
        server_id,
        key.public().to_string(),
    )?;
    let link = descriptor.to_link()?;
    let format = match command {
        DirectCommand::Share { format } => format,
        _ => DirectShareFormat::Link,
    };
    match format {
        DirectShareFormat::Link => println!("{link}"),
        DirectShareFormat::Code => {
            let directory = config.directory_url.as_deref().context("Configure and enable directory publication before sharing a code")?;
            let path = direct_publication::state_path(&config.key_file)
                .join(direct_publication::PUBLISHED);
            let published: direct_publication::PublishedConnection = ferrex_connect::persistence::read_json(&path, 16 * 1024)?.context("No published connection yet; share the full link or wait for publication")?;
            anyhow::ensure!(
                directory_base(&published.directory_url)?
                    == directory_base(directory)?,
                "Publication belongs to another directory"
            );
            let now = unix_now()?;
            published.record.verify_for(&descriptor, None, now)?;
            let join = published.receipt.join_link(directory, now)?;
            let current = DirectoryClient::new(directory)?
                .join(&published.receipt.code)
                .await?;
            anyhow::ensure!(
                current.server_id == descriptor.server_id
                    && current.endpoint_key == descriptor.endpoint_key,
                "Connection code does not match this server; share a full link"
            );
            eprintln!(
                "Paste this code link into Ferrex. Expires at Unix time {}. It grants no account access.",
                published.receipt.expires_at
            );
            println!("{join}");
        }
        DirectShareFormat::Qr | DirectShareFormat::Svg => {
            let code = qrcode::QrCode::new(link.as_bytes()).context("Connection link is too large for QR; share the text link instead")?;
            if matches!(format, DirectShareFormat::Svg) {
                println!(
                    "{}",
                    code.render::<qrcode::render::svg::Color>()
                        .min_dimensions(640, 640)
                        .build()
                );
            } else {
                use qrcode::render::unicode::Dense1x2;
                eprintln!(
                    "Scan with the phone that has Ferrex installed. If the terminal wraps, export --format svg instead."
                );
                println!(
                    "{}",
                    code.render::<Dense1x2>()
                        .dark_color(Dense1x2::Light)
                        .light_color(Dense1x2::Dark)
                        .build()
                );
            }
        }
    }
    Ok(())
}

async fn run_server(args: ServeArgs) -> anyhow::Result<()> {
    let asked = asked_to_stop();
    let started = tokio::select! {
        started = load_runtime_config(&args, Who::Server) => started?,
        // There is nothing yet that would have to end in good order.
        () = asked.cancelled() => return Ok(()),
    };
    // It ends last, so that nothing the others say is missing.
    let log_ends = CancellationToken::new();
    let log = tokio::spawn(ferrex_server::infra::log::keep::write(
        started.settings.home().to_path_buf(),
        log_ends.clone(),
    ));
    let mut result =
        run_server_with_hooks(&args, &started, &ProdStartupHooks, asked).await;
    let ConfigBootstrap { database, .. } = started;
    if let Some(why) = database.ended() {
        // Whatever else went wrong came of it.
        result = Err(anyhow::anyhow!(why));
    }
    if let Err(error) = &result {
        error!("{error:#}");
    }
    database.stop().await;
    log_ends.cancel();
    let _ = log.await;
    result
}

async fn run_server_with_hooks<H>(
    args: &ServeArgs,
    started: &ConfigBootstrap,
    hooks: &H,
    asked: CancellationToken,
) -> anyhow::Result<()>
where
    H: StartupHooks,
{
    let config = Arc::clone(&started.config);
    let database = &started.database;
    #[cfg(feature = "demo")]
    let demo_coordinator = started.demo_coordinator.clone();

    let wired = async {
        let tuning_statements =
            resolve_postgres_tuning_statements(database.address()).await;
        wire_app_resources(
            Arc::clone(&config),
            Arc::clone(&started.settings),
            database.address(),
            tuning_statements,
            Arc::clone(&started.tmdb_provider),
            #[cfg(feature = "demo")]
            demo_coordinator.clone(),
        )
        .await
    };
    let ResourceBootstrap {
        context,
        state,
        keeper,
    } = tokio::select! {
        wired = wired => wired?,
        // A backup, a restore or an update can take long. Whatever this cuts
        // off, the next start puts in order and begins anew.
        () = asked.cancelled() => {
            info!("stopping before the server has started");
            return Ok(());
        }
    };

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
    let tls = resolve_tls_paths(args, &config.settings);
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

    let direct_listener =
        ferrex_server::infra::direct_connect::start(&state).await?;
    let shutdown = context.shutdown_token();
    if let Some(keeper) = keeper {
        tokio::spawn(keeper.run(shutdown.child_token()));
    }
    let mut catalog_worker = ferrex_server::infra::catalog_projection::CatalogProjectionWorker::spawn_with_cancellation(
        context.postgres().pool().clone(), shutdown.child_token());
    let broadcasts =
        ferrex_server::infra::broadcast::start(&state, shutdown.child_token())
            .await;
    let inspection = ferrex_server::infra::playback::inspector::spawn(
        Arc::clone(state.inspector()),
        shutdown.child_token(),
    );
    let markers = ferrex_server::infra::playback::markers::spawn(
        state.clone(),
        shutdown.child_token(),
    );
    let playbacks = ferrex_server::infra::playback::service::spawn(
        Arc::clone(state.playbacks()),
        shutdown.child_token(),
    );
    ferrex_server::infra::settings::moved::take_over(&state).await?;
    ferrex_server::infra::settings::start(&state);
    tokio::spawn(ferrex_server::infra::settings::watch(
        state.clone(),
        shutdown.child_token(),
    ));
    tokio::spawn(ferrex_server::infra::connections::watch(
        state.clone(),
        shutdown.child_token(),
    ));
    tokio::spawn(ferrex_server::infra::connections::notify::watch::watch(
        state.clone(),
        shutdown.child_token(),
    ));
    tokio::spawn(ferrex_server::infra::connections::programs::watch::watch(
        state.clone(),
        shutdown.child_token(),
    ));
    tokio::spawn(ferrex_server::infra::origins::refresh::watch(
        state.clone(),
        shutdown.child_token(),
    ));
    tokio::spawn(ferrex_server::infra::needs::watch(
        state.clone(),
        shutdown.child_token(),
    ));
    tokio::spawn(ferrex_server::infra::backup::watch(
        state.clone(),
        shutdown.child_token(),
    ));
    tokio::spawn(ferrex_server::infra::upkeep::watch(
        state.clone(),
        shutdown.child_token(),
    ));
    tokio::spawn(ferrex_server::infra::matches::watch(
        state.clone(),
        shutdown.child_token(),
    ));
    tokio::spawn(ferrex_server::infra::machine::watch(
        state.machine().clone(),
        config.cache_root().to_path_buf(),
        shutdown.child_token(),
    ));
    let hardware = ferrex_server::infra::playback::service::explore(
        Arc::clone(state.playbacks()),
        shutdown.child_token(),
    );
    let remote = context.remote();
    let remote_shutdown = shutdown.clone();
    tokio::spawn(async move {
        remote_shutdown.cancelled().await;
        remote.shutdown();
    });
    let signal_token = shutdown.clone();
    let database_ends = database.end();
    let signal_task = tokio::spawn(async move {
        tokio::select! {
            () = asked.cancelled() => {
                info!(phase = "signal", "server shutdown requested");
            }
            // Nobody can use a server without its database.
            () = database_ends => {}
        }
        signal_token.cancel();
    });
    let ServerSetup { router, mode } =
        build_server_setup(state, Arc::clone(&config), args).await?;
    let result: anyhow::Result<()> = async {
        let handle = axum_server::Handle::new();
        tokio::spawn(ferrex_server::infra::health::tell(
            started.settings.home().to_path_buf(),
            tls.terminates_here(),
            handle.clone(),
        ));
        database.write_down();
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
    if let Some(listener) = direct_listener {
        listener.close().await;
    }
    let cleanup_started = std::time::Instant::now();
    info!(
        phase = "watchers_and_catalog",
        "server shutdown phase started"
    );
    let orchestrator = context.scan_control().orchestrator();
    tokio::join!(
        orchestrator.shutdown_filesystem_watchers(),
        catalog_worker.shutdown(),
        async {
            if let Some(broadcasts) = broadcasts {
                drop(broadcasts.await)
            }
        },
        // The next server goes on with the watch parties.
        async {
            let stopped = context.remote();
            let saved = stopped.stopped();
            let _ = tokio::time::timeout(Duration::from_secs(3), saved).await;
        },
        async { drop(inspection.await) },
        async { drop(markers.await) },
        async { drop(playbacks.await) },
        async { drop(hardware.await) }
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
    if database.is_own() {
        // It sends away whoever does not let go of a connection.
        let postgres = context.postgres();
        let close = postgres.pool().close();
        let _ = tokio::time::timeout(Duration::from_millis(500), close).await;
    }
    result
}

/// Listens for the wish to stop from the first moment. The system does not
/// end the first process of a container unless it listens.
fn asked_to_stop() -> CancellationToken {
    let asked = CancellationToken::new();
    let token = asked.clone();
    tokio::spawn(async move {
        shutdown_signal().await;
        token.cancel();
    });
    asked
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

#[cfg(test)]
mod tests {
    use super::{
        ResolvedTlsPaths, ServeArgs, ServerMode, determine_server_mode,
        resolve_tls_paths,
    };
    use ferrex_settings::{Declared, Layer, Settings, Value, catalog::network};
    use std::path::PathBuf;

    fn sample_args() -> ServeArgs {
        ServeArgs {
            cert: None,
            key: None,
            port: None,
            host: None,
            claim_reset: false,
            catalog_rehearsal: false,
            #[cfg(feature = "demo")]
            demo: false,
            tls_min_version: Some("1.3".to_string()),
            tls_cipher_suites: None,
        }
    }

    #[test]
    fn an_argument_goes_before_the_setting() {
        let mut layer = Layer::default();
        for (key, path) in [
            (&network::CERTIFICATE, "/etc/set-cert.pem"),
            (&network::CERTIFICATE_KEY, "/etc/set-key.pem"),
        ] {
            layer.set(key.setting(), Some(Value::Text(path.into())));
        }
        let settings = Settings::new(Declared::default(), layer);
        let mut args = sample_args();
        args.cert = Some(PathBuf::from("cert-from-args.pem"));

        let resolved = resolve_tls_paths(&args, &settings);
        assert_eq!(resolved.cert, Some(PathBuf::from("cert-from-args.pem")));
        assert_eq!(resolved.key, Some(PathBuf::from("/etc/set-key.pem")));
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
                catalog_rehearsal: false,
                #[cfg(feature = "demo")]
                demo: false,
            },
            &Settings::default(),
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
                catalog_rehearsal: false,
                #[cfg(feature = "demo")]
                demo: false,
            },
            &Settings::default(),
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
