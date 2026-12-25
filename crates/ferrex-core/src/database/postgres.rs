use crate::database::repositories::{
    folder_inventory::PostgresFolderInventoryRepository,
    processing_status::PostgresProcessingStatusRepository,
    rbac::PostgresRbacRepository,
    sync_sessions::PostgresSyncSessionsRepository,
    users::PostgresUsersRepository,
    watch_status::PostgresWatchStatusRepository,
};
use crate::domain::scan::fs_watch::event_bus::PostgresFileChangeEventBus;
use crate::error::{MediaError, Result};
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions, PgSslMode},
};
use std::{fmt, path::Path, sync::Arc};
use tracing::{info, warn};

/// Statistics about the connection pool
#[derive(Debug, Clone)]
pub struct PoolStats {
    pub size: u32,
    pub idle: u32,
    pub max_size: u32,
    pub min_idle: u32,
}

#[derive(Clone)]
pub struct PostgresDatabase {
    pool: PgPool,
    max_connections: u32,
    min_connections: u32,
    users: PostgresUsersRepository,
    rbac: PostgresRbacRepository,
    watch_status: PostgresWatchStatusRepository,
    sync_sessions: PostgresSyncSessionsRepository,
    folder_inventory: PostgresFolderInventoryRepository,
    processing_status: PostgresProcessingStatusRepository,
}

impl fmt::Debug for PostgresDatabase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let pool_size = self.pool.size();
        let idle = self.pool.num_idle();

        f.debug_struct("PostgresDatabase")
            .field("pool_size", &pool_size)
            .field("idle_connections", &idle)
            .field("max_connections", &self.max_connections)
            .field("min_connections", &self.min_connections)
            .finish()
    }
}

/// How many connections the server may use at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolSize {
    pub most: u32,
    /// Kept open while nothing happens.
    pub kept: u32,
}

impl Default for PoolSize {
    fn default() -> Self {
        Self { most: 100, kept: 5 }
    }
}

impl PostgresDatabase {
    pub async fn new(
        connection_string: &str,
        tuning_statements: Option<Vec<String>>,
        size: PoolSize,
    ) -> Result<Self> {
        let max_connections = size.most.max(1);
        let min_connections = size.kept.min(max_connections);

        // Configure pool for optimal bulk query performance
        // Integrate env-aware connection option builder to reduce duplication and centralize DSN parsing.
        let connect_options = Self::build_connect_options(connection_string)?;
        let tuning_statements = Arc::new(tuning_statements.unwrap_or_default());
        let pg_pool = PgPoolOptions::new()
            .max_connections(max_connections) // Configurable for different workloads
            .min_connections(min_connections) // Maintain idle connections
            .acquire_timeout(std::time::Duration::from_secs(30)) // Longer timeout for bulk ops
            .max_lifetime(std::time::Duration::from_secs(1800)) // 30 min lifetime
            .idle_timeout(std::time::Duration::from_secs(600)) // 10 min idle timeout
            .test_before_acquire(true) // Ensure connections are healthy
            // Ensure unqualified names resolve to application schema first.
            .after_connect({
                let tuning_statements = Arc::clone(&tuning_statements);
                move |conn, _meta| {
                    let tuning_statements = Arc::clone(&tuning_statements);
                    Box::pin(async move {
                        // Safe to set even if schema doesn't yet exist; Postgres allows arbitrary names in search_path.
                        let _ =
                            sqlx::query!("SET search_path = ferrex, public")
                                .execute(&mut *conn)
                                .await;
                        for statement in tuning_statements.iter() {
                            // Dynamic SQLx allowlist: runtime PostgreSQL
                            // session tuning `SET` utility statements; see
                            // docs/sqlx-dynamic-query-allowlist.md.
                            if let Err(e) =
                                sqlx::query(statement).execute(&mut *conn).await
                            {
                                warn!(
                                    statement,
                                    error = %e,
                                    "postgres tuning statement failed"
                                );
                            }
                        }
                        Ok(())
                    })
                }
            })
            .connect_with(connect_options)
            .await
            .map_err(|e| {
                MediaError::Internal(format!(
                    "Database connection failed: {}",
                    e
                ))
            })?;

        info!(
            "Database pool initialized with max_connections={}, min_connections={}",
            max_connections, min_connections
        );

        let pool = pg_pool;
        let users = PostgresUsersRepository::new(pool.clone());
        let rbac = PostgresRbacRepository::new(pool.clone());
        let watch_status = PostgresWatchStatusRepository::new(pool.clone());
        let sync_sessions = PostgresSyncSessionsRepository::new(pool.clone());
        let folder_inventory =
            PostgresFolderInventoryRepository::new(pool.clone());
        let processing_status =
            PostgresProcessingStatusRepository::new(pool.clone());

        Ok(PostgresDatabase {
            pool,
            max_connections,
            min_connections,
            users,
            rbac,
            watch_status,
            sync_sessions,
            folder_inventory,
            processing_status,
        })
    }

    /// Says what to change if Ferrex cannot use this database.
    pub async fn preflight_only(&self) -> Result<()> {
        super::ordinary::check(&self.pool).await
    }

    /// Create a PostgresDatabase from an existing pool (mainly for testing)
    pub fn from_pool(pool: PgPool) -> Self {
        // Use default values for test pools
        let max_connections = 20;
        let min_connections = 5;

        let users = PostgresUsersRepository::new(pool.clone());
        let rbac = PostgresRbacRepository::new(pool.clone());
        let watch_status = PostgresWatchStatusRepository::new(pool.clone());
        let sync_sessions = PostgresSyncSessionsRepository::new(pool.clone());
        let folder_inventory =
            PostgresFolderInventoryRepository::new(pool.clone());
        let processing_status =
            PostgresProcessingStatusRepository::new(pool.clone());
        //let file_watch = PostgresFileWatchRepository::new(pool.clone());

        PostgresDatabase {
            pool,
            max_connections,
            min_connections,
            users,
            rbac,
            watch_status,
            sync_sessions,
            folder_inventory,
            processing_status,
            //file_watch,
        }
    }

    fn build_connect_options(
        connection_string: &str,
    ) -> Result<PgConnectOptions> {
        use tracing::debug;

        let trimmed = connection_string.trim();

        let mut options = if trimmed.is_empty() {
            PgConnectOptions::new()
        } else {
            trimmed.parse::<PgConnectOptions>().map_err(|e| {
                MediaError::Internal(format!(
                    "Invalid PostgreSQL connection string: {}",
                    e
                ))
            })?
        };

        // Only apply `DATABASE_NAME` as a fallback when the connection string
        // does not already specify a database.
        //
        // Rationale: demo mode (and other callers) may intentionally rewrite
        // the database in `DATABASE_URL`. Unconditionally overriding it here
        // forces all connections back to the primary database, which can lead
        // to demo data being written into production/dev databases.
        if options.get_database().is_none()
            && let Ok(db_name) = std::env::var("DATABASE_NAME")
            && !db_name.is_empty()
        {
            options = options.database(&db_name);
        }

        if let Ok(user) = std::env::var("PGUSER")
            && !user.is_empty()
        {
            options = options.username(&user);
        }

        if let Ok(password) = std::env::var("PGPASSWORD")
            && !password.is_empty()
        {
            options = options.password(&password);
        }

        let mut using_socket = false;

        if let Ok(host) = std::env::var("PGHOST") {
            if !host.is_empty() {
                if host.starts_with('/') {
                    options = options.socket(Path::new(&host));
                    using_socket = true;
                    debug!("Using PostgreSQL socket from PGHOST at {}", host);
                } else {
                    options = options.host(&host);
                    debug!("Using PostgreSQL host from PGHOST: {}", host);
                }
            }
        } else if let Ok(socket_dir) = std::env::var("PG_SOCKET_DIR")
            && !socket_dir.is_empty()
        {
            options = options.socket(Path::new(&socket_dir));
            using_socket = true;
            debug!(
                "Using PostgreSQL socket from PG_SOCKET_DIR at {}",
                socket_dir
            );
        }

        if let Ok(port) = std::env::var("PGPORT")
            && let Ok(port) = port.parse::<u16>()
        {
            options = options.port(port);
        }

        if using_socket && std::env::var("PGSSLMODE").is_err() {
            options = options.ssl_mode(PgSslMode::Disable);
        }

        Ok(options)
    }

    /// Get a reference to the connection pool for use in extension modules
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub fn file_change_event_bus(&self) -> PostgresFileChangeEventBus {
        PostgresFileChangeEventBus::from_postgres(self)
    }

    pub(crate) fn users_repository(&self) -> &PostgresUsersRepository {
        &self.users
    }

    pub(crate) fn rbac_repository(&self) -> &PostgresRbacRepository {
        &self.rbac
    }

    pub(crate) fn watch_status_repository(
        &self,
    ) -> &PostgresWatchStatusRepository {
        &self.watch_status
    }

    pub(crate) fn sync_sessions_repository(
        &self,
    ) -> &PostgresSyncSessionsRepository {
        &self.sync_sessions
    }

    pub(crate) fn folder_inventory_repository(
        &self,
    ) -> &PostgresFolderInventoryRepository {
        &self.folder_inventory
    }

    pub(crate) fn processing_status_repository(
        &self,
    ) -> &PostgresProcessingStatusRepository {
        &self.processing_status
    }

    /// Get connection pool statistics for monitoring
    pub fn pool_stats(&self) -> PoolStats {
        PoolStats {
            size: self.pool.size(),
            idle: self.pool.num_idle() as u32,
            max_size: self.max_connections,
            min_idle: self.min_connections,
        }
    }

    // Repository methods for better organization

    /// Run migrations after performing preflight checks.
    pub async fn initialize_schema(&self) -> Result<()> {
        self.preflight_only().await?;

        let mut conn = self.pool.acquire().await.map_err(|e| {
            MediaError::Internal(format!("Database connection failed: {}", e))
        })?;
        conn.close_on_drop();
        sqlx::query!("SET search_path = ferrex, public")
            .execute(&mut *conn)
            .await
            .map_err(|e| {
                MediaError::Internal(format!(
                    "Failed to set migration search_path: {}",
                    e
                ))
            })?;

        crate::database::catalog_migrations::run_guarded(
            conn,
            &crate::MIGRATOR,
        )
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Migration failed: {}", e))
        })?;

        Ok(())
    }
}
