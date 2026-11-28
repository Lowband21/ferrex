//! DB-backed library-scoped series continue-watching repository coverage.

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    future::Future,
    net::TcpListener,
    path::PathBuf,
    process::{Child, Command, Stdio},
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use ferrex_core::{
    database::{
        repositories::{
            content_access::PostgresContentAccessRepository,
            watch_status::PostgresWatchStatusRepository,
        },
        repository_ports::{
            content_access::ContentAccessRepository,
            watch_status::WatchStatusRepository,
        },
    },
    domain::{
        content_access::AuthorizedCorpus,
        watch::{ContinueWatchingActionHint, ContinueWatchingItem},
    },
};
use ferrex_model::{LibraryId, VideoMediaType};
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use tempfile::TempDir;
use url::Url;
use uuid::Uuid;

const FALLBACK_ADMIN_DATABASE_URL: &str = "postgresql://postgres@127.0.0.1:55432/postgres?options=-csearch_path%3Dferrex,public";
const PROBE_CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
const TEMP_POSTGRES_START_TIMEOUT: Duration = Duration::from_secs(15);

struct TestDatabase {
    admin_database_url: String,
    database_name: String,
    pool: PgPool,
    _server: Option<TempPostgres>,
}

impl TestDatabase {
    async fn create() -> Result<Self> {
        let requested_admin_url = std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| FALLBACK_ADMIN_DATABASE_URL.to_owned());

        let probe_result =
            connect_pool(&requested_admin_url, 1, PROBE_CONNECT_TIMEOUT).await;

        match probe_result {
            Ok(pool) => {
                pool.close().await;
                Self::create_on_admin_url(requested_admin_url, None).await
            }
            Err(connect_error) => {
                let temp_postgres = TempPostgres::start(&requested_admin_url).await.with_context(
                    || {
                        format!(
                            "{} was unreachable ({connect_error:#}); failed to start temporary PostgreSQL",
                            display_database_url(&requested_admin_url)
                        )
                    },
                )?;
                let admin_database_url =
                    temp_postgres.admin_database_url.clone();
                Self::create_on_admin_url(
                    admin_database_url,
                    Some(temp_postgres),
                )
                .await
            }
        }
    }

    async fn create_on_admin_url(
        admin_database_url: String,
        server: Option<TempPostgres>,
    ) -> Result<Self> {
        let database_name = unique_test_database_name();
        let admin_pool =
            connect_pool(&admin_database_url, 1, Duration::from_secs(5))
                .await
                .with_context(|| {
                    format!(
                        "failed to connect to setup test database {}",
                        display_database_url(&admin_database_url)
                    )
                })?;

        sqlx::query(&format!(
            "CREATE DATABASE {}",
            quote_ident(&database_name)
        ))
        .execute(&admin_pool)
        .await
        .with_context(|| {
            format!("failed to create test database {database_name}")
        })?;
        admin_pool.close().await;

        let database_url =
            database_url_with_database(&admin_database_url, &database_name)?;
        let pool = connect_pool(&database_url, 5, Duration::from_secs(5))
            .await
            .with_context(|| {
                format!(
                    "failed to connect to isolated test database {}",
                    display_database_url(&database_url)
                )
            })?;

        ensure_connected_to(&pool, &database_name).await?;

        ferrex_core::MIGRATOR.run(&pool).await.with_context(|| {
            "failed to migrate isolated test database; ensure the PostgreSQL server has the pg_uuidv7 extension available"
        })?;

        Ok(Self {
            admin_database_url,
            database_name,
            pool,
            _server: server,
        })
    }

    async fn cleanup(self) -> Result<()> {
        self.pool.close().await;

        let admin_pool = connect_pool(
            &self.admin_database_url,
            1,
            Duration::from_secs(5),
        )
        .await
        .with_context(|| {
            format!(
                "failed to reconnect to setup test database {} for cleanup",
                display_database_url(&self.admin_database_url)
            )
        })?;
        let cleanup_result = sqlx::query(&format!(
            "DROP DATABASE IF EXISTS {} WITH (FORCE)",
            quote_ident(&self.database_name)
        ))
        .execute(&admin_pool)
        .await
        .with_context(|| {
            format!("failed to drop test database {}", self.database_name)
        });
        admin_pool.close().await;

        cleanup_result.map(|_| ())
    }
}

struct TempPostgres {
    child: Child,
    admin_database_url: String,
    log_path: PathBuf,
    _temp_dir: TempDir,
}

impl TempPostgres {
    async fn start(requested_admin_url: &str) -> Result<Self> {
        let requested_url =
            Url::parse(requested_admin_url).with_context(|| {
                format!("invalid DATABASE_URL: {requested_admin_url}")
            })?;
        if !is_loopback_postgres_url(&requested_url) {
            bail!(
                "DATABASE_URL {} is unreachable and does not point at localhost; refusing to start a temporary replacement server",
                display_database_url(requested_admin_url)
            );
        }

        let username = if requested_url.username().is_empty() {
            "postgres"
        } else {
            requested_url.username()
        };
        let temp_dir = TempDir::new()
            .context("failed to create temporary PostgreSQL directory")?;
        let data_dir = temp_dir.path().join("data");
        let socket_dir = temp_dir.path().join("socket");
        fs::create_dir(&socket_dir)
            .context("failed to create temporary PostgreSQL socket dir")?;

        let initdb = Command::new("initdb")
            .arg("-D")
            .arg(&data_dir)
            .arg("--username")
            .arg(username)
            .arg("--auth=trust")
            .arg("--encoding=UTF8")
            .arg("--no-locale")
            .output()
            .context("failed to execute initdb; run tests inside `nix develop .#ferrex-player`")?;
        if !initdb.status.success() {
            bail!(
                "initdb failed with status {}\nstdout:\n{}\nstderr:\n{}",
                initdb.status,
                String::from_utf8_lossy(&initdb.stdout),
                String::from_utf8_lossy(&initdb.stderr)
            );
        }

        let port = free_local_port()?;
        let log_path = temp_dir.path().join("postgres.log");
        let log = File::create(&log_path)
            .context("failed to create temporary PostgreSQL log")?;
        let child = Command::new("postgres")
            .arg("-D")
            .arg(&data_dir)
            .arg("-h")
            .arg("127.0.0.1")
            .arg("-p")
            .arg(port.to_string())
            .arg("-k")
            .arg(&socket_dir)
            .arg("-c")
            .arg("listen_addresses=127.0.0.1")
            .arg("-c")
            .arg("fsync=off")
            .arg("-c")
            .arg("synchronous_commit=off")
            .arg("-c")
            .arg("full_page_writes=off")
            .stdout(Stdio::from(
                log.try_clone()
                    .context("failed to clone temporary PostgreSQL log handle")?,
            ))
            .stderr(Stdio::from(log))
            .spawn()
            .context("failed to execute postgres; run tests inside `nix develop .#ferrex-player`")?;

        let admin_database_url = temp_admin_database_url(&requested_url, port)?;
        let mut server = Self {
            child,
            admin_database_url,
            log_path,
            _temp_dir: temp_dir,
        };
        server.wait_until_ready().await?;

        Ok(server)
    }

    async fn wait_until_ready(&mut self) -> Result<()> {
        let started_at = Instant::now();

        loop {
            if let Some(status) = self
                .child
                .try_wait()
                .context("failed to poll temporary PostgreSQL process")?
            {
                bail!(
                    "temporary PostgreSQL exited during startup with {status}\n{}",
                    self.formatted_log()
                );
            }

            if let Ok(pool) = connect_pool(
                &self.admin_database_url,
                1,
                Duration::from_millis(250),
            )
            .await
            {
                pool.close().await;
                return Ok(());
            }

            if started_at.elapsed() > TEMP_POSTGRES_START_TIMEOUT {
                bail!(
                    "timed out waiting for temporary PostgreSQL to accept connections\n{}",
                    self.formatted_log()
                );
            }

            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn formatted_log(&self) -> String {
        match fs::read_to_string(&self.log_path) {
            Ok(log) if !log.trim().is_empty() => {
                format!("postgres log:\n{log}")
            }
            Ok(_) => "postgres log was empty".to_owned(),
            Err(error) => format!("failed to read postgres log: {error}"),
        }
    }
}

impl Drop for TempPostgres {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

async fn connect_pool(
    database_url: &str,
    max_connections: u32,
    timeout: Duration,
) -> Result<PgPool> {
    let connect_options = PgConnectOptions::from_str(database_url)
        .with_context(|| format!("invalid PostgreSQL URL: {database_url}"))?;

    PgPoolOptions::new()
        .max_connections(max_connections)
        .acquire_timeout(timeout)
        .connect_with(connect_options)
        .await
        .with_context(|| {
            format!(
                "failed to connect to {}",
                display_database_url(database_url)
            )
        })
}

fn database_url_with_database(
    admin_database_url: &str,
    database_name: &str,
) -> Result<String> {
    let mut url = Url::parse(admin_database_url).with_context(|| {
        format!("invalid PostgreSQL URL: {admin_database_url}")
    })?;
    select_database(&mut url, database_name);
    Ok(url.to_string())
}

/// Fails unless `pool` is connected to `expected`. The message names only
/// the databases, never the URL, so credentials cannot reach test output.
async fn ensure_connected_to(pool: &PgPool, expected: &str) -> Result<()> {
    let actual: String = sqlx::query_scalar("SELECT current_database()::text")
        .fetch_one(pool)
        .await
        .context("failed to read current_database()")?;
    if actual != expected {
        bail!(
            "isolated test database URL selected database {actual:?} instead of the requested {expected:?}"
        );
    }
    Ok(())
}

/// Points `url` at `database_name`. sqlx applies a `dbname` query parameter
/// after the URL path, and the socket-style URLs that
/// `scripts/dev/sqlx-db.sh` writes carry one, so it must be dropped or the
/// new path is silently ignored. Rewriting the remaining pairs may re-encode
/// their values (e.g. `,` as `%2C`); sqlx decodes them to the same values.
fn select_database(url: &mut Url, database_name: &str) {
    if url.query_pairs().any(|(key, _)| key == "dbname") {
        let kept: Vec<(String, String)> = url
            .query_pairs()
            .filter(|(key, _)| key != "dbname")
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect();
        if kept.is_empty() {
            url.set_query(None);
        } else {
            url.query_pairs_mut().clear().extend_pairs(kept);
        }
    }
    // A fresh database does not inherit the `search_path` that the dev cluster
    // scopes to the shared `ferrex` database (`ALTER ROLE .. IN DATABASE`), and
    // the migrations and queries use unqualified names in the `ferrex` schema.
    let has_search_path = url
        .query_pairs()
        .any(|(key, value)| key == "options" && value.contains("search_path"));
    if !has_search_path {
        url.query_pairs_mut()
            .append_pair("options", "-csearch_path=ferrex,public");
    }
    url.set_path(&format!("/{database_name}"));
}

fn temp_admin_database_url(requested_url: &Url, port: u16) -> Result<String> {
    let mut url = requested_url.clone();
    url.set_host(Some("127.0.0.1"))
        .context("failed to set temporary PostgreSQL host")?;
    url.set_port(Some(port)).map_err(|_| {
        anyhow::anyhow!("failed to set temporary PostgreSQL port")
    })?;
    select_database(&mut url, "postgres");
    Ok(url.to_string())
}

fn unique_test_database_name() -> String {
    format!(
        "ferrex_test_{}_{}",
        std::process::id(),
        Uuid::new_v4().simple()
    )
}

fn quote_ident(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
}

fn is_loopback_postgres_url(url: &Url) -> bool {
    matches!(
        url.host_str(),
        Some("127.0.0.1" | "localhost" | "::1") | None
    )
}

fn free_local_port() -> Result<u16> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .context("failed to reserve a temporary PostgreSQL port")?;
    let port = listener
        .local_addr()
        .context("failed to read temporary PostgreSQL listener address")?
        .port();
    drop(listener);
    Ok(port)
}

fn display_database_url(database_url: &str) -> String {
    match Url::parse(database_url) {
        Ok(mut url) => {
            if url.password().is_some() {
                let _ = url.set_password(Some("****"));
            }
            url.to_string()
        }
        Err(_) => database_url.to_owned(),
    }
}

async fn seed_library(pool: &PgPool, id: Uuid, name: &str) -> Result<()> {
    sqlx::query(
        r#"
        INSERT INTO libraries (id, name, library_type, paths)
        VALUES ($1, $2, 'tvshows', ARRAY['/tmp'])
        "#,
    )
    .bind(id)
    .bind(name)
    .execute(pool)
    .await?;

    Ok(())
}

async fn seed_series(
    pool: &PgPool,
    library_id: Uuid,
    series_id: Uuid,
    tmdb_id: i64,
    title: &str,
) -> Result<()> {
    sqlx::query(
        r#"
        INSERT INTO series (id, library_id, tmdb_id, title)
        VALUES ($1, $2, $3, $4)
        "#,
    )
    .bind(series_id)
    .bind(library_id)
    .bind(tmdb_id)
    .bind(title)
    .execute(pool)
    .await?;

    Ok(())
}

async fn seed_season(
    pool: &PgPool,
    library_id: Uuid,
    series_id: Uuid,
    season_id: Uuid,
    tmdb_series_id: i64,
) -> Result<()> {
    sqlx::query(
        r#"
        INSERT INTO season_references (
            id, series_id, season_number, tmdb_series_id, library_id
        )
        VALUES ($1, $2, 1, $3, $4)
        "#,
    )
    .bind(season_id)
    .bind(series_id)
    .bind(tmdb_series_id)
    .bind(library_id)
    .execute(pool)
    .await?;

    Ok(())
}

async fn seed_episode(
    pool: &PgPool,
    library_id: Uuid,
    series_id: Uuid,
    season_id: Uuid,
    episode_id: Uuid,
    file_id: Uuid,
    tmdb_series_id: i64,
    episode_number: i16,
) -> Result<()> {
    sqlx::query(
        r#"
        INSERT INTO media_files (
            id, library_id, media_id, media_type, file_path, filename, file_size
        )
        VALUES ($1, $2, $3, 'episode', $4, $5, 100)
        "#,
    )
    .bind(file_id)
    .bind(library_id)
    .bind(episode_id)
    .bind(format!("/tmp/{library_id}/{episode_id}.mkv"))
    .bind(format!("{episode_id}.mkv"))
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO episode_references (
            id, series_id, season_id, file_id,
            season_number, episode_number, tmdb_series_id
        )
        VALUES ($1, $2, $3, $4, 1, $5, $6)
        "#,
    )
    .bind(episode_id)
    .bind(series_id)
    .bind(season_id)
    .bind(file_id)
    .bind(episode_number)
    .bind(tmdb_series_id)
    .execute(pool)
    .await?;

    Ok(())
}

async fn seed_series_with_episodes(
    pool: &PgPool,
    library_id: Uuid,
    series_id: Uuid,
    season_id: Uuid,
    tmdb_series_id: i64,
    title: &str,
    episode_ids: &[Uuid],
) -> Result<()> {
    seed_series(pool, library_id, series_id, tmdb_series_id, title).await?;
    seed_season(pool, library_id, series_id, season_id, tmdb_series_id).await?;

    for (index, episode_id) in episode_ids.iter().copied().enumerate() {
        seed_episode(
            pool,
            library_id,
            series_id,
            season_id,
            episode_id,
            Uuid::from_u128(100_000 + episode_id.as_u128()),
            tmdb_series_id,
            (index + 1) as i16,
        )
        .await?;
    }

    Ok(())
}

async fn seed_episode_state(
    pool: &PgPool,
    user_id: Uuid,
    tmdb_series_id: i64,
    episode_number: i16,
    position: f32,
    duration: f32,
    last_watched: i64,
    is_completed: bool,
) -> Result<()> {
    sqlx::query(
        r#"
        INSERT INTO user_episode_state (
            user_id, tmdb_series_id, season_number, episode_number,
            position, duration, last_watched, is_completed
        )
        VALUES ($1, $2, 1, $3, $4, $5, $6, $7)
        "#,
    )
    .bind(user_id)
    .bind(tmdb_series_id)
    .bind(episode_number)
    .bind(position)
    .bind(duration)
    .bind(last_watched)
    .bind(is_completed)
    .execute(pool)
    .await?;

    Ok(())
}

async fn seed_user(pool: &PgPool, user_id: Uuid) -> Result<()> {
    sqlx::query("INSERT INTO users (id, username, display_name) VALUES ($1, $2, 'Watch fixture')")
        .bind(user_id)
        .bind(format!("watch-fixture-{user_id}"))
        .execute(pool)
        .await?;
    Ok(())
}

#[tokio::test]
async fn library_series_continue_watching_scopes_targets_and_exclusions()
-> Result<()> {
    let database = TestDatabase::create().await?;
    let pool = database.pool.clone();

    let user_id = Uuid::from_u128(1);
    seed_user(&pool, user_id).await?;
    let library_id = Uuid::from_u128(10);
    let other_library_id = Uuid::from_u128(11);
    seed_library(&pool, library_id, "series-library").await?;
    seed_library(&pool, other_library_id, "other-series-library").await?;

    let resume_series_id = Uuid::from_u128(100);
    let resume_episode_id = Uuid::from_u128(101);
    seed_series_with_episodes(
        &pool,
        library_id,
        resume_series_id,
        Uuid::from_u128(102),
        10_000,
        "Resume Show",
        &[resume_episode_id, Uuid::from_u128(103)],
    )
    .await?;
    seed_episode_state(&pool, user_id, 10_000, 1, 120.0, 1_200.0, 1_000, false)
        .await?;

    let next_series_id = Uuid::from_u128(200);
    let next_episode_id = Uuid::from_u128(202);
    seed_series_with_episodes(
        &pool,
        library_id,
        next_series_id,
        Uuid::from_u128(203),
        20_000,
        "Next Show",
        &[Uuid::from_u128(201), next_episode_id],
    )
    .await?;
    seed_episode_state(&pool, user_id, 20_000, 1, 1.0, 1.0, 900, true).await?;

    let done_series_id = Uuid::from_u128(300);
    seed_series_with_episodes(
        &pool,
        library_id,
        done_series_id,
        Uuid::from_u128(302),
        30_000,
        "Done Show",
        &[Uuid::from_u128(301)],
    )
    .await?;
    seed_episode_state(&pool, user_id, 30_000, 1, 1.0, 1.0, 800, true).await?;

    let noise_series_id = Uuid::from_u128(350);
    seed_series_with_episodes(
        &pool,
        library_id,
        noise_series_id,
        Uuid::from_u128(352),
        35_000,
        "Noise Show",
        &[Uuid::from_u128(351), Uuid::from_u128(353)],
    )
    .await?;
    seed_episode_state(&pool, user_id, 35_000, 1, 5.0, 1_200.0, 1_200, false)
        .await?;

    let outside_series_id = Uuid::from_u128(400);
    seed_series_with_episodes(
        &pool,
        other_library_id,
        outside_series_id,
        Uuid::from_u128(402),
        40_000,
        "Outside Show",
        &[Uuid::from_u128(401)],
    )
    .await?;
    seed_episode_state(&pool, user_id, 40_000, 1, 120.0, 1_200.0, 1_100, false)
        .await?;

    let repo = PostgresWatchStatusRepository::new(pool);
    let items = repo
        .get_library_series_continue_watching(
            user_id,
            LibraryId(library_id),
            10,
        )
        .await?;

    assert_eq!(items.len(), 2);
    assert_eq!(items[0].series_id, resume_series_id);
    assert_eq!(items[0].library_id, LibraryId(library_id));
    assert_eq!(items[0].action_episode_id, Some(resume_episode_id));
    assert_eq!(items[0].action_hint, ContinueWatchingActionHint::Resume);
    assert_eq!(items[0].last_watched, 1_000);

    assert_eq!(items[1].series_id, next_series_id);
    assert_eq!(items[1].library_id, LibraryId(library_id));
    assert_eq!(items[1].action_episode_id, Some(next_episode_id));
    assert_eq!(
        items[1].action_hint,
        ContinueWatchingActionHint::NextEpisode
    );
    assert_eq!(items[1].last_watched, 900);

    assert!(items.iter().all(|item| item.series_id != done_series_id));
    assert!(items.iter().all(|item| item.series_id != noise_series_id));
    assert!(items.iter().all(|item| item.series_id != outside_series_id));

    drop(repo);
    database.cleanup().await?;

    Ok(())
}

#[tokio::test]
async fn continue_watching_next_up_skips_specials() -> Result<()> {
    let database = TestDatabase::create().await?;
    let pool = database.pool.clone();
    let id = Uuid::from_u128;

    let user_id = id(7);
    seed_user(&pool, user_id).await?;
    let library_id = id(70);
    seed_library(&pool, library_id, "specials-library").await?;
    let series_id = id(700);
    let tmdb_series_id = 70_000_i64;
    let next_episode_id = id(712);
    seed_series_with_episodes(
        &pool,
        library_id,
        series_id,
        id(701),
        tmdb_series_id,
        "Specials Show",
        &[id(711), next_episode_id],
    )
    .await?;
    // A Specials folder is season 0, which sorts before season 1.
    let specials_season_id = id(702);
    let special_episode_id = id(720);
    let special_file_id = id(721);
    sqlx::query(
        "INSERT INTO season_references (id, series_id, season_number, tmdb_series_id, library_id) VALUES ($1, $2, 0, $3, $4)",
    )
    .bind(specials_season_id)
    .bind(series_id)
    .bind(tmdb_series_id)
    .bind(library_id)
    .execute(&pool)
    .await?;
    sqlx::query("INSERT INTO media_files (id, library_id, media_id, media_type, file_path, filename, file_size) VALUES ($1, $2, $3, 'episode', $4, $5, 100)")
        .bind(special_file_id)
        .bind(library_id)
        .bind(special_episode_id)
        .bind(format!("/tmp/{library_id}/{special_episode_id}.mkv"))
        .bind(format!("{special_episode_id}.mkv"))
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO episode_references (id, series_id, season_id, file_id, season_number, episode_number, tmdb_series_id) VALUES ($1, $2, $3, $4, 0, 1, $5)")
        .bind(special_episode_id)
        .bind(series_id)
        .bind(specials_season_id)
        .bind(special_file_id)
        .bind(tmdb_series_id)
        .execute(&pool)
        .await?;
    seed_episode_state(
        &pool,
        user_id,
        tmdb_series_id,
        1,
        1_000.0,
        1_000.0,
        5_000,
        true,
    )
    .await?;

    let repo = PostgresWatchStatusRepository::new(pool);
    let items = repo
        .get_library_series_continue_watching(
            user_id,
            LibraryId(library_id),
            10,
        )
        .await?;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].action_episode_id, Some(next_episode_id));
    assert_eq!(
        items[0].action_hint,
        ContinueWatchingActionHint::NextEpisode
    );
    assert_eq!(items[0].subtitle.as_deref(), Some("Next up: S01E02"));

    let legacy = repo.get_continue_watching(user_id, 10).await?;
    assert_eq!(legacy.len(), 1);
    assert_eq!(legacy[0].media_id, next_episode_id);
    assert_eq!(
        legacy[0].action_hint,
        ContinueWatchingActionHint::NextEpisode
    );
    assert_eq!(legacy[0].subtitle.as_deref(), Some("Next up: S01E02"));

    drop(repo);
    database.cleanup().await?;
    Ok(())
}

#[tokio::test]
async fn library_series_continue_watching_orders_by_activity_title_and_id()
-> Result<()> {
    let database = TestDatabase::create().await?;
    let pool = database.pool.clone();

    let user_id = Uuid::from_u128(2);
    seed_user(&pool, user_id).await?;
    let library_id = Uuid::from_u128(20);
    seed_library(&pool, library_id, "series-library-sorting").await?;

    let alpha_low_id = Uuid::from_u128(501);
    seed_series_with_episodes(
        &pool,
        library_id,
        alpha_low_id,
        Uuid::from_u128(502),
        50_100,
        "Alpha",
        &[Uuid::from_u128(503)],
    )
    .await?;
    seed_episode_state(&pool, user_id, 50_100, 1, 120.0, 1_200.0, 1_000, false)
        .await?;

    let alpha_high_id = Uuid::from_u128(601);
    seed_series_with_episodes(
        &pool,
        library_id,
        alpha_high_id,
        Uuid::from_u128(602),
        60_100,
        "Alpha",
        &[Uuid::from_u128(603)],
    )
    .await?;
    seed_episode_state(&pool, user_id, 60_100, 1, 120.0, 1_200.0, 1_000, false)
        .await?;

    let beta_id = Uuid::from_u128(701);
    seed_series_with_episodes(
        &pool,
        library_id,
        beta_id,
        Uuid::from_u128(702),
        70_100,
        "Beta",
        &[Uuid::from_u128(703)],
    )
    .await?;
    seed_episode_state(&pool, user_id, 70_100, 1, 120.0, 1_200.0, 1_000, false)
        .await?;

    let latest_id = Uuid::from_u128(801);
    seed_series_with_episodes(
        &pool,
        library_id,
        latest_id,
        Uuid::from_u128(802),
        80_100,
        "Later Activity",
        &[Uuid::from_u128(803)],
    )
    .await?;
    seed_episode_state(&pool, user_id, 80_100, 1, 120.0, 1_200.0, 1_500, false)
        .await?;

    let repo = PostgresWatchStatusRepository::new(pool);
    let items = repo
        .get_library_series_continue_watching(
            user_id,
            LibraryId(library_id),
            10,
        )
        .await?;

    assert_eq!(
        items.iter().map(|item| item.series_id).collect::<Vec<_>>(),
        vec![latest_id, alpha_low_id, alpha_high_id, beta_id]
    );

    let limited = repo
        .get_library_series_continue_watching(user_id, LibraryId(library_id), 2)
        .await?;
    assert_eq!(limited.len(), 2);
    assert_eq!(limited[0].series_id, latest_id);
    assert_eq!(limited[1].series_id, alpha_low_id);

    drop(repo);
    database.cleanup().await?;

    Ok(())
}

#[tokio::test]
async fn library_series_meaningful_watch_state_ids_scope_and_filter_noise()
-> Result<()> {
    let database = TestDatabase::create().await?;
    let pool = database.pool.clone();

    let user_id = Uuid::from_u128(3);
    seed_user(&pool, user_id).await?;
    let library_id = Uuid::from_u128(30);
    let other_library_id = Uuid::from_u128(31);
    seed_library(&pool, library_id, "series-library-watch-state").await?;
    seed_library(&pool, other_library_id, "other-series-library-watch-state")
        .await?;

    let resume_series_id = Uuid::from_u128(1_100);
    seed_series_with_episodes(
        &pool,
        library_id,
        resume_series_id,
        Uuid::from_u128(1_101),
        51_000,
        "Resume State Show",
        &[Uuid::from_u128(1_102)],
    )
    .await?;
    seed_episode_state(&pool, user_id, 51_000, 1, 120.0, 1_200.0, 1_000, false)
        .await?;

    let completed_series_id = Uuid::from_u128(1_200);
    seed_series_with_episodes(
        &pool,
        library_id,
        completed_series_id,
        Uuid::from_u128(1_201),
        52_000,
        "Completed State Show",
        &[Uuid::from_u128(1_202)],
    )
    .await?;
    seed_episode_state(&pool, user_id, 52_000, 1, 1.0, 1.0, 900, true).await?;

    let unwatched_series_id = Uuid::from_u128(1_300);
    seed_series_with_episodes(
        &pool,
        library_id,
        unwatched_series_id,
        Uuid::from_u128(1_301),
        53_000,
        "Unwatched Show",
        &[Uuid::from_u128(1_302)],
    )
    .await?;

    let noisy_series_id = Uuid::from_u128(1_400);
    seed_series_with_episodes(
        &pool,
        library_id,
        noisy_series_id,
        Uuid::from_u128(1_401),
        54_000,
        "Noise Show",
        &[Uuid::from_u128(1_402)],
    )
    .await?;
    seed_episode_state(&pool, user_id, 54_000, 1, 5.0, 1_200.0, 800, false)
        .await?;

    let outside_series_id = Uuid::from_u128(1_500);
    seed_series_with_episodes(
        &pool,
        other_library_id,
        outside_series_id,
        Uuid::from_u128(1_501),
        55_000,
        "Outside State Show",
        &[Uuid::from_u128(1_502)],
    )
    .await?;
    seed_episode_state(&pool, user_id, 55_000, 1, 120.0, 1_200.0, 1_100, false)
        .await?;

    let repo = PostgresWatchStatusRepository::new(pool);
    let watched_ids = repo
        .list_library_series_ids_with_meaningful_watch_state(
            user_id,
            LibraryId(library_id),
        )
        .await?
        .into_iter()
        .collect::<HashSet<_>>();

    assert_eq!(
        watched_ids,
        HashSet::from([resume_series_id, completed_series_id])
    );
    assert!(!watched_ids.contains(&unwatched_series_id));
    assert!(!watched_ids.contains(&noisy_series_id));
    assert!(!watched_ids.contains(&outside_series_id));

    drop(repo);
    database.cleanup().await?;

    Ok(())
}

async fn seed_movie_library(pool: &PgPool, id: Uuid, name: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO libraries (id, name, library_type, paths) VALUES ($1, $2, 'movies', ARRAY['/tmp'])",
    )
    .bind(id)
    .bind(name)
    .execute(pool)
    .await?;
    Ok(())
}

async fn seed_movie(
    pool: &PgPool,
    library_id: Uuid,
    movie_id: Uuid,
    file_id: Uuid,
    tmdb_id: i64,
    title: &str,
) -> Result<()> {
    sqlx::query("INSERT INTO media_files (id, library_id, media_id, media_type, file_path, filename, file_size) VALUES ($1, $2, $3, 'movie', $4, $5, 100)")
        .bind(file_id)
        .bind(library_id)
        .bind(movie_id)
        .bind(format!("/tmp/{library_id}/{movie_id}.mkv"))
        .bind(format!("{movie_id}.mkv"))
        .execute(pool)
        .await?;
    sqlx::query("INSERT INTO movie_references (id, library_id, file_id, tmdb_id, title, batch_id) VALUES ($1, $2, $3, $4, $5, 1)")
        .bind(movie_id)
        .bind(library_id)
        .bind(file_id)
        .bind(tmdb_id)
        .bind(title)
        .execute(pool)
        .await?;
    Ok(())
}

async fn seed_movie_progress(
    pool: &PgPool,
    user_id: Uuid,
    media_uuid: Uuid,
    position: f32,
    duration: f32,
    last_watched: i64,
) -> Result<()> {
    sqlx::query("INSERT INTO user_watch_progress (user_id, media_uuid, media_type, position, duration, last_watched, updated_at) VALUES ($1, $2, 0, $3, $4, $5, $5)")
        .bind(user_id)
        .bind(media_uuid)
        .bind(position)
        .bind(duration)
        .bind(last_watched)
        .execute(pool)
        .await?;
    Ok(())
}

fn continue_item_value(item: &ContinueWatchingItem) -> serde_json::Value {
    serde_json::to_value(item).expect("continue item serializes")
}

/// Every library's bounded build must equal the matching prefix of its full,
/// never-truncated build (the pre-cutoff algorithm: build all, sort, truncate),
/// and the authorized row must equal the full row restricted to the movies plus
/// each library's admitted series prefix (stable global sort of a subsequence).
#[tokio::test]
async fn continue_watching_bounded_build_matches_full_build_prefixes()
-> Result<()> {
    use ContinueWatchingActionHint::{NextEpisode, Resume};

    let database = TestDatabase::create().await?;
    let pool = database.pool.clone();
    let id = Uuid::from_u128;

    let user_id = id(4);
    seed_user(&pool, user_id).await?;
    let library_a = id(40);
    let library_b = id(41);
    let library_movies = id(42);
    seed_library(&pool, library_a, "continue-a").await?;
    seed_library(&pool, library_b, "continue-b").await?;
    seed_movie_library(&pool, library_movies, "continue-movies").await?;

    // (library, series, tmdb, title, episodes, states(ep, pos, dur, last, done))
    type State = (i16, f32, f32, i64, bool);
    let series: Vec<(Uuid, u128, i64, &str, u128, Vec<State>)> = vec![
        // Resume-eligible.
        (
            library_a,
            4_001,
            41_001,
            "Resume Early",
            2,
            vec![(1, 200.0, 1_000.0, 9_000, false)],
        ),
        // Fully watched with no next episode: a candidate that builds nothing.
        (
            library_a,
            4_002,
            41_002,
            "Done Show",
            1,
            vec![(1, 1_000.0, 1_000.0, 8_900, true)],
        ),
        // At the completion threshold but not completed: candidate, no item.
        (
            library_a,
            4_003,
            41_003,
            "Threshold Show",
            2,
            vec![(1, 990.0, 1_000.0, 8_800, false)],
        ),
        // Completed-only history with a next episode.
        (
            library_a,
            4_004,
            41_004,
            "Next Show",
            2,
            vec![(1, 1_000.0, 1_000.0, 8_700, true)],
        ),
        // Equal activity, case-differing titles: SQL orders these by
        // LOWER(title), id while Rust orders ALPHA < Alpha < alpha < beta.
        (
            library_a,
            4_010,
            41_010,
            "alpha",
            1,
            vec![(1, 200.0, 1_000.0, 8_000, false)],
        ),
        (
            library_a,
            4_011,
            41_011,
            "Alpha",
            1,
            vec![(1, 200.0, 1_000.0, 8_000, false)],
        ),
        (
            library_a,
            4_012,
            41_012,
            "ALPHA",
            1,
            vec![(1, 200.0, 1_000.0, 8_000, false)],
        ),
        (
            library_a,
            4_013,
            41_013,
            "beta",
            1,
            vec![(1, 200.0, 1_000.0, 8_000, false)],
        ),
        (
            library_a,
            4_020,
            41_020,
            "Older",
            1,
            vec![(1, 200.0, 1_000.0, 7_000, false)],
        ),
        // Completed history plus a later-numbered resumable episode.
        (
            library_a,
            4_021,
            41_021,
            "Mixed",
            3,
            vec![
                (1, 1_000.0, 1_000.0, 6_000, true),
                (2, 300.0, 1_000.0, 5_500, false),
            ],
        ),
        // Below every resume threshold: never a candidate.
        (
            library_a,
            4_022,
            41_022,
            "Noise",
            1,
            vec![(1, 5.0, 1_000.0, 9_500, false)],
        ),
        (
            library_b,
            4_101,
            41_101,
            "Bravo",
            1,
            vec![(1, 200.0, 1_000.0, 8_000, false)],
        ),
        (
            library_b,
            4_102,
            41_102,
            "bravo next",
            2,
            vec![(1, 1_000.0, 1_000.0, 7_500, true)],
        ),
        (
            library_b,
            4_103,
            41_103,
            "Charlie Threshold",
            2,
            vec![(1, 990.0, 1_000.0, 9_100, false)],
        ),
        (
            library_b,
            4_104,
            41_104,
            "Delta",
            1,
            vec![(1, 400.0, 1_000.0, 6_900, false)],
        ),
    ];
    for (library, series_id, tmdb, title, episodes, states) in &series {
        let episode_ids = (0..*episodes)
            .map(|n| id(series_id * 100 + 10 + n))
            .collect::<Vec<_>>();
        seed_series_with_episodes(
            &pool,
            *library,
            id(*series_id),
            id(series_id * 100 + 1),
            *tmdb,
            title,
            &episode_ids,
        )
        .await?;
        for (episode, position, duration, last, done) in states {
            seed_episode_state(
                &pool, user_id, *tmdb, *episode, *position, *duration, *last,
                *done,
            )
            .await?;
        }
    }
    // Logical and file-alias movie progress, including both for one movie.
    let movie = |n: u128| (id(4_200 + n), id(4_300 + n));
    for n in 1..=5 {
        let (movie_id, file_id) = movie(n);
        seed_movie(
            &pool,
            library_movies,
            movie_id,
            file_id,
            42_000 + n as i64,
            &format!("Movie {n}"),
        )
        .await?;
    }
    seed_movie_progress(&pool, user_id, movie(1).0, 200.0, 1_000.0, 8_500)
        .await?;
    seed_movie_progress(&pool, user_id, movie(2).1, 250.0, 1_000.0, 8_000)
        .await?;
    seed_movie_progress(&pool, user_id, movie(3).0, 300.0, 1_000.0, 7_200)
        .await?;
    seed_movie_progress(&pool, user_id, movie(3).1, 310.0, 1_000.0, 6_800)
        .await?;
    seed_movie_progress(&pool, user_id, movie(4).0, 10.0, 1_000.0, 9_900)
        .await?;
    seed_movie_progress(&pool, user_id, movie(5).1, 990.0, 1_000.0, 9_800)
        .await?;

    let repo = PostgresWatchStatusRepository::new(pool.clone());
    const UNBOUNDED: usize = 1_000;
    let mut full_by_library = HashMap::new();
    for library in [library_a, library_b, library_movies] {
        let full = repo
            .get_library_series_continue_watching(
                user_id,
                LibraryId(library),
                UNBOUNDED,
            )
            .await?;
        for limit in 0..=full.len() + 1 {
            let bounded = repo
                .get_library_series_continue_watching(
                    user_id,
                    LibraryId(library),
                    limit,
                )
                .await?;
            assert_eq!(
                bounded,
                full[..limit.min(full.len())],
                "library {library} limit {limit}"
            );
        }
        full_by_library.insert(library, full);
    }
    let shape = |library: Uuid| {
        full_by_library[&library]
            .iter()
            .map(|item| (item.series_id, item.action_hint, item.last_watched))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        shape(library_a),
        vec![
            (id(4_001), Resume, 9_000),
            (id(4_004), NextEpisode, 8_700),
            (id(4_012), Resume, 8_000),
            (id(4_011), Resume, 8_000),
            (id(4_010), Resume, 8_000),
            (id(4_013), Resume, 8_000),
            (id(4_020), Resume, 7_000),
            (id(4_021), Resume, 6_000),
        ]
    );
    assert_eq!(
        full_by_library[&library_a][7].action_episode_id,
        Some(id(4_021 * 100 + 11)),
        "resume wins over next-up after completed history"
    );
    assert_eq!(
        shape(library_b),
        vec![
            (id(4_101), Resume, 8_000),
            (id(4_102), NextEpisode, 7_500),
            (id(4_104), Resume, 6_900),
        ]
    );
    assert!(full_by_library[&library_movies].is_empty());

    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(user_id)
        .await?;
    assert_eq!(corpus.library_ids().len(), 3);
    let full = repo
        .get_continue_watching_authorized(&corpus, UNBOUNDED, false)
        .await?;
    assert!(full.len() < 100, "fixture must stay below the global cap");
    assert_eq!(
        full.iter()
            .filter(|item| item.media_type == VideoMediaType::Movie)
            .map(|item| (item.card_media_id, item.last_watched))
            .collect::<Vec<_>>(),
        vec![
            (movie(1).0, 8_500),
            (movie(2).0, 8_000),
            (movie(3).0, 7_200),
            (movie(3).0, 6_800),
        ],
        "logical and alias progress resolve to logical movie cards"
    );
    for limit in 0..=full.len() + 1 {
        let admitted = full_by_library
            .values()
            .flat_map(|items| items.iter().take(limit))
            .map(|item| item.series_id)
            .collect::<HashSet<_>>();
        let expected = full
            .iter()
            .filter(|item| {
                item.media_type == VideoMediaType::Movie
                    || admitted.contains(&item.card_media_id)
            })
            .take(limit.min(100))
            .map(continue_item_value)
            .collect::<Vec<_>>();
        let actual = repo
            .get_continue_watching_authorized(&corpus, limit, false)
            .await?
            .iter()
            .map(continue_item_value)
            .collect::<Vec<_>>();
        assert_eq!(actual, expected, "authorized limit {limit}");
    }

    drop(repo);
    database.cleanup().await?;
    Ok(())
}

async fn set_file_available(
    pool: &PgPool,
    file_id: Uuid,
    available: bool,
) -> Result<()> {
    sqlx::query("UPDATE media_files SET is_available = $2, tombstoned_at = CASE WHEN $2 THEN NULL ELSE now() END WHERE id = $1")
        .bind(file_id)
        .bind(available)
        .execute(pool)
        .await?;
    Ok(())
}

/// (card, target, hint) of each authorized Continue Watching item.
async fn continue_targets(
    repo: &PostgresWatchStatusRepository,
    corpus: &AuthorizedCorpus,
) -> Result<Vec<(Uuid, Uuid, ContinueWatchingActionHint)>> {
    Ok(repo
        .get_continue_watching_authorized(corpus, 20, false)
        .await?
        .into_iter()
        .map(|item| (item.card_media_id, item.media_id, item.action_hint))
        .collect())
}

/// A scan tombstones a deleted file but keeps its reference and progress
/// rows; Continue Watching must not offer it.
#[tokio::test]
async fn continue_watching_skips_unavailable_files() -> Result<()> {
    use ContinueWatchingActionHint::{NextEpisode, Resume};

    let database = TestDatabase::create().await?;
    let pool = database.pool.clone();
    let id = Uuid::from_u128;
    let episode_file = |episode: Uuid| id(100_000 + episode.as_u128());

    let user_id = id(8);
    seed_user(&pool, user_id).await?;
    let series_library = id(80);
    let movie_library = id(81);
    seed_library(&pool, series_library, "unavailable-series").await?;
    seed_movie_library(&pool, movie_library, "unavailable-movies").await?;

    // Logical progress and legacy progress keyed by the file id.
    let (logical_movie, logical_file) = (id(8_101), id(8_102));
    let (alias_movie, alias_file) = (id(8_201), id(8_202));
    seed_movie(
        &pool,
        movie_library,
        logical_movie,
        logical_file,
        81_001,
        "Logical",
    )
    .await?;
    seed_movie(
        &pool,
        movie_library,
        alias_movie,
        alias_file,
        81_002,
        "Alias",
    )
    .await?;
    seed_movie_progress(&pool, user_id, logical_movie, 500.0, 1_000.0, 9_000)
        .await?;
    seed_movie_progress(&pool, user_id, alias_file, 400.0, 1_000.0, 8_900)
        .await?;

    // E1 completed and E2 in progress; E1 completed and E2 unwatched.
    let resume_series = id(8_300);
    let resume_episodes = [id(8_311), id(8_312), id(8_313)];
    seed_series_with_episodes(
        &pool,
        series_library,
        resume_series,
        id(8_301),
        83_000,
        "Resume Show",
        &resume_episodes,
    )
    .await?;
    seed_episode_state(&pool, user_id, 83_000, 1, 1.0, 1.0, 8_000, true)
        .await?;
    seed_episode_state(&pool, user_id, 83_000, 2, 300.0, 1_000.0, 8_100, false)
        .await?;
    let next_series = id(8_400);
    let next_episodes = [id(8_411), id(8_412), id(8_413)];
    seed_series_with_episodes(
        &pool,
        series_library,
        next_series,
        id(8_401),
        84_000,
        "Next Show",
        &next_episodes,
    )
    .await?;
    seed_episode_state(&pool, user_id, 84_000, 1, 1.0, 1.0, 7_000, true)
        .await?;

    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(user_id)
        .await?;
    let repo = PostgresWatchStatusRepository::new(pool.clone());

    assert_eq!(
        continue_targets(&repo, &corpus).await?,
        vec![
            (logical_movie, logical_movie, Resume),
            (alias_movie, alias_movie, Resume),
            (resume_series, resume_episodes[1], Resume),
            (next_series, next_episodes[1], NextEpisode),
        ]
    );

    for file in [
        logical_file,
        alias_file,
        episode_file(resume_episodes[1]),
        episode_file(next_episodes[1]),
    ] {
        set_file_available(&pool, file, false).await?;
    }
    assert_eq!(
        continue_targets(&repo, &corpus).await?,
        vec![
            (resume_series, resume_episodes[2], NextEpisode),
            (next_series, next_episodes[2], NextEpisode),
        ],
        "tombstoned movies drop out and next-up skips tombstoned episodes"
    );

    set_file_available(&pool, logical_file, true).await?;
    set_file_available(&pool, episode_file(resume_episodes[1]), true).await?;
    assert_eq!(
        continue_targets(&repo, &corpus).await?,
        vec![
            (logical_movie, logical_movie, Resume),
            (resume_series, resume_episodes[1], Resume),
            (next_series, next_episodes[2], NextEpisode),
        ],
        "restored files return"
    );

    drop(repo);
    database.cleanup().await?;
    Ok(())
}

/// Counts executed sqlx statements on the current thread only.
struct SqlxStatementCounter(Arc<AtomicUsize>);

impl tracing::Subscriber for SqlxStatementCounter {
    fn register_callsite(
        &self,
        _: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        tracing::subscriber::Interest::sometimes()
    }
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target() == "sqlx::query"
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(
        &self,
        _: &tracing::span::Id,
        _: &tracing::span::Id,
    ) {
    }
    fn event(&self, event: &tracing::Event<'_>) {
        if event.metadata().target() == "sqlx::query" {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

async fn count_sqlx_statements<F: Future>(future: F) -> (usize, F::Output) {
    let counter = Arc::new(AtomicUsize::new(0));
    let dispatch =
        tracing::Dispatch::new(SqlxStatementCounter(counter.clone()));
    // #[tokio::test] polls this future on the current thread.
    let _guard = tracing::dispatcher::set_default(&dispatch);
    let output = future.await;
    (counter.load(Ordering::Relaxed), output)
}

#[tokio::test]
async fn continue_watching_statement_count_is_bounded_by_limit() -> Result<()> {
    let database = TestDatabase::create().await?;
    let pool = database.pool.clone();
    let id = Uuid::from_u128;
    let few = id(5);
    let many = id(6);
    seed_user(&pool, few).await?;
    seed_user(&pool, many).await?;
    let library = id(50);
    seed_library(&pool, library, "continue-statements").await?;
    for n in 0..200u128 {
        let tmdb = 600_000 + n as i64;
        seed_series_with_episodes(
            &pool,
            library,
            id(60_000 + n * 10),
            id(60_000 + n * 10 + 1),
            tmdb,
            &format!("Series {n:03}"),
            &[id(60_000 + n * 10 + 2)],
        )
        .await?;
        for (user, watched) in [(few, n < 10), (many, true)] {
            if watched {
                seed_episode_state(
                    &pool,
                    user,
                    tmdb,
                    1,
                    200.0,
                    1_000.0,
                    10_000 + n as i64,
                    false,
                )
                .await?;
            }
        }
    }
    let content = PostgresContentAccessRepository::new(pool.clone());
    let repo = PostgresWatchStatusRepository::new(pool.clone());
    let mut measured = Vec::new();
    for user in [few, many] {
        let corpus = content.resolve_corpus(user).await?;
        let (statements, items) = count_sqlx_statements(
            repo.get_continue_watching_authorized(&corpus, 20, false),
        )
        .await;
        measured.push((items?.len(), statements));
    }
    println!(
        "CONTINUE_STATEMENT_EVIDENCE {}",
        serde_json::json!({
            "limit": 20,
            "watched_series_10": {"items": measured[0].0, "statements": measured[0].1},
            "watched_series_200": {"items": measured[1].0, "statements": measured[1].1},
        })
    );
    assert_eq!(measured[0].0, 10);
    assert_eq!(measured[1].0, 20);
    assert!(
        measured[0].1 > 10,
        "sqlx statement events were not observed"
    );
    // 190 extra watched series may add at most the 10 extra admitted items'
    // resume statements, never one statement per candidate series.
    assert!(
        measured[1].1 <= measured[0].1 + 10,
        "continue statements grew with candidates: {measured:?}"
    );

    drop(repo);
    database.cleanup().await?;
    Ok(())
}
