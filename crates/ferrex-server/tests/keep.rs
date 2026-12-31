//! What comes back after somebody deleted the database, and what must not.

use anyhow::{Context, Result, anyhow, bail, ensure};
use axum::Router;
use axum_test::TestServer;
use ferrex_connect::{Bridge, ConnectionDescriptor};
use ferrex_console::{
    libraries::Kind,
    review::{DECIDE, Decided, Decision, REVIEW, Review, Verdict},
};
use ferrex_core::{
    api::{routes::v1, types::admin::ResetDatabaseRequest},
    database::PostgresDatabase,
    domain::server_changes::Author,
};
use ferrex_server::infra::{
    app_state::AppState,
    backup::nothing::{self, Refused},
    keep::{self, Keeper, Start, Trouble},
    needs,
    startup::NoopStartupHooks,
};
use scanned::Scanned;
use serde_json::{Value, json};
use sqlx::{
    ConnectOptions, Connection, PgConnection, PgPool,
    postgres::{PgConnectOptions, PgListener, PgPoolOptions},
};
use std::{
    fs,
    net::{SocketAddr, TcpListener, UdpSocket},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

mod common;
#[path = "fixtures/console.rs"]
mod console;
#[path = "fixtures/scanned.rs"]
mod scanned;
#[path = "keep/sign_in.rs"]
mod sign_in_security;
#[path = "fixtures/tmdb.rs"]
mod tmdb;

const SERVER: &str = "server.json";
const LIBRARIES: &str = "libraries.json";
const PEOPLE: &str = "people.json";
const MATCHES: &str = "matches.json";
const FILES: [&str; 4] = [SERVER, LIBRARIES, PEOPLE, MATCHES];

async fn api(pool: &PgPool) -> Result<(TestServer, AppState, TempDir)> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, work) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|error| anyhow!(error.to_string()))?;
    Ok((server, state, work))
}

async fn make_admin(pool: &PgPool, account: Uuid) -> Result<()> {
    sqlx::query(
        "INSERT INTO user_roles (user_id, role_id, granted_by)
         SELECT $1, id, $1 FROM roles WHERE name = 'admin'",
    )
    .bind(account)
    .execute(pool)
    .await?;
    Ok(())
}

async fn person(pool: &PgPool, name: &str) -> Result<Uuid> {
    Ok(sqlx::query_scalar(
        "INSERT INTO users (username, display_name) VALUES ($1, $1)
         RETURNING id",
    )
    .bind(name)
    .fetch_one(pool)
    .await?)
}

async fn library(pool: &PgPool, name: &str, folder: &Path) -> Result<Uuid> {
    fs::create_dir_all(folder)?;
    Ok(sqlx::query_scalar(
        "INSERT INTO libraries (name, library_type, paths)
         VALUES ($1, 'movies', ARRAY[$2]) RETURNING id",
    )
    .bind(name)
    .bind(folder.to_string_lossy())
    .fetch_one(pool)
    .await?)
}

/// Somebody deletes the database and makes a new one with the same name. To
/// drop every table at once would take more locks than the tests have
/// together, so the old one only gets out of the way.
async fn delete_database(pool: &PgPool) -> Result<PgPool> {
    sqlx::raw_sql(
        "DO $$ DECLARE one text; BEGIN
             FOR one IN SELECT extname FROM pg_extension
                        WHERE extname <> 'plpgsql'
             LOOP EXECUTE format('DROP EXTENSION %I CASCADE', one); END LOOP;
         END $$;
         ALTER SCHEMA ferrex RENAME TO lost;
         ALTER SCHEMA public RENAME TO lost_as_well;
         CREATE SCHEMA public;",
    )
    .execute(pool)
    .await?;
    // Open connections still know the types of the old one.
    let options = (*pool.connect_options()).clone();
    Ok(PgPoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await?)
}

async fn new_database(pool: &PgPool) -> Result<PgPool> {
    let pool = delete_database(pool).await?;
    PostgresDatabase::from_pool(pool.clone())
        .initialize_schema()
        .await?;
    Ok(pool)
}

async fn count(pool: &PgPool, table: &str) -> Result<i64> {
    let count = format!("SELECT count(*) FROM ferrex.{table}");
    Ok(sqlx::query_scalar(&count).fetch_one(pool).await?)
}

async fn server_id(pool: &PgPool) -> Result<Uuid> {
    let id = "SELECT server_id FROM ferrex.content_access_server";
    Ok(sqlx::query_scalar(id).fetch_one(pool).await?)
}

fn read(folder: &Path) -> [Option<String>; 4] {
    FILES.map(|name| fs::read_to_string(folder.join(name)).ok())
}

fn parsed(path: &Path) -> Result<Value> {
    Ok(serde_json::from_str(&fs::read_to_string(path)?)?)
}

/// The server as it is installed, with direct access for paired devices.
struct Installed {
    database: String,
    work: PathBuf,
    /// Its own folder.
    folder: PathBuf,
    direct: SocketAddr,
}

struct Running {
    child: Child,
    url: String,
    log: PathBuf,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Running {
    /// Waits until it answers. Fails if it ends instead.
    async fn comes_up(&mut self) -> Result<()> {
        let began = Instant::now();
        while reqwest::get(format!("{}/ping", self.url)).await.is_err() {
            let ended = self.child.try_wait()?;
            if ended.is_some() || began.elapsed() > Duration::from_secs(60) {
                bail!("no server: {}", fs::read_to_string(&self.log)?);
            }
            sleep(Duration::from_millis(100)).await;
        }
        Ok(())
    }

    /// The code for the first account. Only a server without any has one.
    async fn setup_code(&self) -> Result<String> {
        let began = Instant::now();
        loop {
            let log = fs::read_to_string(&self.log)?;
            let code = log
                .split_once("Its setup code is ")
                .and_then(|(_, rest)| rest.split_once('.'));
            if let Some((code, _)) = code {
                return Ok(code.into());
            }
            if began.elapsed() > Duration::from_secs(60) {
                bail!("no code: {log}");
            }
            sleep(Duration::from_millis(100)).await;
        }
    }
}

impl Installed {
    fn new(pool: &PgPool, work: &Path) -> Result<Self> {
        let folder = work.join("home");
        fs::create_dir_all(&folder)?;
        // The passwords were set by the app in this process.
        let settings = fs::read_to_string(work.join("test.env"))?
            .replace("test-pepper", "integration-test-pepper")
            .replace("test-token-key", "integration-test-hmac");
        fs::write(work.join("server.env"), settings)?;
        Ok(Self {
            database: pool.connect_options().to_url_lossy().into(),
            work: work.into(),
            folder,
            direct: UdpSocket::bind("127.0.0.1:0")?.local_addr()?,
        })
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferrex-server"));
        command
            .env_clear()
            .current_dir(&self.work)
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("FERREX_ENV_FILE", self.work.join("server.env"))
            .env("DATABASE_URL", &self.database)
            .env("DB_MAX_CONNECTIONS", "10")
            .env("DB_MIN_CONNECTIONS", "1")
            .env("FERREX_POSTGRES_AUTO_TUNE", "false")
            .env("FERREX_DISABLE_FFMPEG", "1")
            .env("STATE_DIRECTORY", &self.folder)
            .env("FERREX_DIRECT_ENABLED", "true")
            .env("FERREX_DIRECT_BIND", self.direct.to_string())
            .env("FERREX_DIRECT_ADDRESSES", self.direct.to_string())
            .env(
                "FERREX_DIRECT_KEY_FILE",
                self.folder.join("direct/identity.json"),
            );
        command
    }

    /// Fails if the server does not come up by itself.
    async fn start(&self) -> Result<Running> {
        self.start_with(|_, _| ()).await
    }

    async fn start_with(
        &self,
        configure: impl FnOnce(&mut Command, &str),
    ) -> Result<Running> {
        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        let log = self.work.join("server.log");
        let output = fs::File::create(&log)?;
        let mut command = self.command();
        configure(&mut command, &format!("http://127.0.0.1:{port}"));
        let mut running = Running {
            child: command
                .args(["--host", "127.0.0.1", "--port", &port.to_string()])
                .stdin(Stdio::null())
                .stdout(output.try_clone()?)
                .stderr(output)
                .spawn()?,
            url: format!("http://127.0.0.1:{port}"),
            log,
        };
        running.comes_up().await?;
        Ok(running)
    }

    /// The link that a device saves when it is paired.
    fn link(&self) -> Result<ConnectionDescriptor> {
        let link = self.command().args(["direct", "descriptor"]).output()?;
        ConnectionDescriptor::from_link(std::str::from_utf8(&link.stdout)?)
    }
}

async fn sign_in(server: &str, name: &str) -> Result<String> {
    let answer: Value = reqwest::Client::new()
        .post(format!("{server}{}", v1::auth::LOGIN))
        .json(&json!({"username": name, "password": "Password#123"}))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let token = answer["data"]["access_token"].as_str();
    Ok(token.context("no token")?.into())
}

async fn get(server: &str, path: &str, token: &str) -> Result<Value> {
    let answer = reqwest::Client::new()
        .get(format!("{server}{path}"))
        .bearer_auth(token)
        .send()
        .await?;
    Ok(answer.error_for_status()?.json().await?)
}

async fn until(holds: impl Fn() -> bool) -> Result<()> {
    let wait = async {
        while !holds() {
            sleep(Duration::from_millis(50)).await;
        }
    };
    timeout(Duration::from_secs(20), wait)
        .await
        .context("nothing happened")
}

/// Waits until the server has written what it was told.
async fn soon(file: &Path, wanted: impl Fn(&Value) -> bool) -> Result<()> {
    until(|| parsed(file).is_ok_and(|content| wanted(&content)))
        .await
        .with_context(|| format!("{file:?} has {:?}", parsed(file)))
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "requires a disposable PostgreSQL server"]
async fn broadcast_roots_recover_closed_until_live_access_is_configured(
    pool: PgPool,
) -> Result<()> {
    let folder = TempDir::new()?;
    let owner = person(&pool, "viewer").await?;
    let origin = Uuid::new_v4();
    let library = Uuid::new_v5(&origin, b"recorded-films");
    let settings = json!({"libraries":[{"library":library,"origin":origin,"name":"Recordings · North · Films",
        "episodic":false,"everyone":true,"audience":[]} ]});
    let configure = || {
        sqlx::query_scalar::<_, bool>("SELECT ferrex.broadcast_configure($1)")
            .bind(settings.clone())
    };
    let access = || {
        sqlx::query_scalar::<_, bool>(
            "SELECT ferrex.content_account_can_read_library($1,$2)",
        )
        .bind(owner)
        .bind(library)
    };
    assert!(configure().fetch_one(&pool).await?);
    assert!(access().fetch_one(&pool).await?);
    // A mixed server folder must keep an existing library's explicit
    // preference without applying it to the recorder's roots.
    let music = TempDir::new()?;
    let albums: Uuid = sqlx::query_scalar(
        "INSERT INTO libraries (name, library_type, paths, music_lookup)
         VALUES ('Albums', 'music', ARRAY[$1], true) RETURNING id",
    )
    .bind(music.path().to_string_lossy())
    .fetch_one(&pool)
    .await?;
    let keeper = Keeper::start(&pool, folder.path()).await;
    keeper.write().await?;
    let saved = parsed(&folder.path().join(LIBRARIES))?;
    assert!(saved["libraries"].as_array().unwrap().iter().any(|row| {
        row["recording_origin"] == json!(origin)
            && row.get("music_lookup").is_none()
    }));
    let restored = new_database(&pool).await?;
    let recovered = Keeper::start(&restored, folder.path()).await;
    assert!(
        matches!(
            recovered.started(),
            Ok(Start::Restored { libraries: 2, .. })
        ),
        "{recovered:?}"
    );
    assert_eq!(count(&restored, "broadcast_roots").await?, 1);
    assert!(!access().fetch_one(&restored).await?);
    assert!(configure().fetch_one(&restored).await?);
    assert!(access().fetch_one(&restored).await?);
    assert_eq!(count(&restored, "libraries").await?, 2);
    let enabled: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM libraries WHERE music_lookup")
            .fetch_all(&restored)
            .await?;
    assert_eq!(enabled, vec![albums]);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_deleted_database_comes_back_as_the_same_server(
    pool: PgPool,
) -> Result<()> {
    const ACCESS: &str = "/api/v1/users/me/content-access";

    let (server, state, work) = api(&pool).await?;
    let work = work.path();
    let (anna, token) =
        common::create_test_account(&server, &state, "anna").await?;
    let (ben, _) = common::create_test_account(&server, &state, "ben").await?;
    make_admin(&pool, anna).await?;
    let films = library(&pool, "Films", &work.join("films")).await?;
    library(&pool, "Series", &work.join("series")).await?;
    server
        .put(&format!("/api/v1/admin/users/{ben}/content-access"))
        .add_header("authorization", format!("Bearer {token}"))
        .json(&json!({
            "expected_revision": 1,
            "all_libraries": false,
            "library_ids": [films],
        }))
        .await
        .assert_status_ok();
    // Nothing has its default, so that whatever is forgotten shows.
    sqlx::raw_sql(&format!(
        "UPDATE libraries SET scan_interval_minutes = 1440, auto_scan = false,
             watch_for_changes = false, analyze_on_scan = true,
             max_retry_attempts = 7, movie_ref_batch_size = 100,
             created_at = '2020-02-03 04:05:06.789+00', last_scan = now()
         WHERE name = 'Films';
         UPDATE libraries SET enabled = false WHERE name = 'Series';
         INSERT INTO libraries (name, library_type, paths, private_owner_id)
         VALUES ('Home', 'personal_videos', ARRAY['{home}'], '{anna}');
         INSERT INTO private_library_members
         SELECT id, '{anna}', '{ben}' FROM libraries WHERE name = 'Home';
         UPDATE users SET email = 'ben@example.org', avatar_url = '/ben.png',
             display_name = 'Ben B.', preferences = '{{\"theme\": \"dark\"}}',
             created_at = '2021-02-03 04:05:06+00'
         WHERE id = '{ben}';
         INSERT INTO users (username, display_name, is_active)
         VALUES ('carl', 'Carl', false);
         UPDATE user_credentials SET pin_hash = 'a hash', pin_updated_at = now()
         WHERE user_id = '{ben}';
         INSERT INTO roles (name, description) VALUES ('kids', 'Only films');
         INSERT INTO role_permissions
         SELECT r.id, p.id FROM roles r, permissions p
         WHERE r.name = 'kids' AND p.name = 'media:read';
         INSERT INTO user_roles (user_id, role_id, granted_by)
         SELECT '{ben}', id, '{anna}' FROM roles WHERE name = 'kids';
         INSERT INTO user_permissions
             (user_id, permission_id, granted, granted_by, reason)
         SELECT '{ben}', id, false, '{anna}', 'Too young' FROM permissions
         WHERE name = 'media:download';
         INSERT INTO match_verdicts (library_id, place, path, verdict,
             subject, tmdb_id, title, year, says, was, before, decided_by)
         VALUES ('{films}', 'The Fall/film.mkv', '/old/The Fall/film.mkv',
             'choose', 'film', 14784, 'The Fall', 2006, 'film', 621191,
             '{{}}', '{anna}');
         INSERT INTO match_verdicts (library_id, place, path, verdict,
             file_size, file_modified, decided_by)
         VALUES ('{films}', 'odd.mkv', '/old/odd.mkv', 'ignore', 5, 7,
             '{ben}');",
        home = work.join("home videos").display(),
    ))
    .execute(&pool)
    .await?;

    let installed = Installed::new(&pool, work)?;
    let folder = &installed.folder;
    let running = installed.start().await?;
    soon(&folder.join(LIBRARIES), |all| {
        all["libraries"][2] != json!(null)
    })
    .await?;
    soon(&folder.join(PEOPLE), |all| {
        all["accounts"][2] != json!(null)
    })
    .await?;
    let paired = installed.link()?;
    let token = sign_in(&running.url, "ben").await?;
    let before = get(&running.url, ACCESS, &token).await?;
    drop(running);
    let kept = read(folder);
    let people = kept[2].clone().context("people")?;

    // Files that are of no use must not keep the server from starting, not
    // even with the key of a server that this database does not know.
    let pool = delete_database(&pool).await?;
    let half = &people[..people.len() / 2];
    fs::write(folder.join(PEOPLE), half)?;
    let running = installed.start().await?;
    let setup = get(&running.url, v1::setup::STATUS, "").await?;
    assert_eq!(setup["data"]["needs_setup"], true);
    drop(running);
    assert_eq!(fs::read_to_string(folder.join(PEOPLE))?, half);

    // With the file in order it is the same server again. The device uses the
    // link that it saved, and refuses any other server behind it.
    fs::write(folder.join(PEOPLE), &people)?;
    let running = installed.start().await?;
    let device = Bridge::start(paired).await?;
    let device = device.base_url();
    let token = sign_in(device, "anna").await?;
    let mine = get(device, v1::roles::MY_PERMISSIONS, &token).await?;
    assert_eq!(mine["data"]["roles"][0]["name"], "admin");
    let token = sign_in(device, "ben").await?;
    let seen = get(device, v1::libraries::COLLECTION, &token).await?;
    let seen = seen["data"].as_array().context("libraries")?;
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0]["name"], "Films");
    assert_eq!(seen[0]["id"], json!(films));

    // Clients ignore an answer that is older than what they know.
    let after = get(device, ACCESS, &token).await?;
    assert_eq!(after["data"]["server_id"], before["data"]["server_id"]);
    for revision in ["policy_revision", "corpus_revision"] {
        assert!(
            after["data"][revision].as_i64()
                > before["data"][revision].as_i64()
        );
    }
    drop(running);

    // Whatever was kept is in the database as it was, or the files would
    // have to change.
    let copy = TempDir::new()?;
    for (name, content) in FILES.iter().zip(&kept) {
        fs::write(copy.path().join(name), content.as_ref().context(*name)?)?;
    }
    let keeper = Keeper::start(&pool, copy.path()).await;
    assert_eq!(keeper.write().await, Ok(Vec::new()));
    let chosen: Vec<(String, Option<Value>)> = sqlx::query_as(
        "SELECT path, before FROM match_verdicts ORDER BY place",
    )
    .fetch_all(&pool)
    .await?;
    let there = |place: &str| {
        let films = work.join("films").join(place);
        (films.to_string_lossy().into_owned(), None)
    };
    assert_eq!(chosen, [there("The Fall/film.mkv"), there("odd.mkv")]);
    let scanned: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT last_scan FROM libraries WHERE id = $1")
            .bind(films)
            .fetch_one(&pool)
            .await?;
    assert_eq!(scanned, None, "its titles are gone and have to be found");
    Ok(())
}

/// Its key is not in the default place, as on NixOS.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_server_that_moves_with_its_backup_keeps_its_paired_devices(
    pool: PgPool,
) -> Result<()> {
    let (server, state, work) = api(&pool).await?;
    common::create_test_account(&server, &state, "anna").await?;
    let old = Installed::new(&pool, work.path())?;
    let running = old.start().await?;
    soon(&old.folder.join(MATCHES), |_| true).await?;
    let paired = old.link()?;
    drop(running);
    let made = old.command().args(["backup", "make"]).output()?;
    ensure!(made.status.success(), "{made:?}");

    // The new machine gets the backup and nothing else.
    delete_database(&pool).await?;
    let backups = old.folder.join("backups");
    let new = Installed {
        folder: work.path().join("new home"),
        ..old
    };
    fs::create_dir(&new.folder)?;
    fs::rename(backups, new.folder.join("backups"))?;
    let still_paired = async || {
        let _running = new.start().await?;
        let device = Bridge::start(paired.clone()).await?;
        sign_in(device.base_url(), "anna").await?;
        assert_eq!(new.link()?, paired);
        anyhow::Ok(())
    };
    still_paired().await?;

    // If it had a server of its own before, the key of that is in the way.
    let place = new.folder.join("direct/identity.json");
    let [ours, other] =
        [paired.server_id, Uuid::new_v4()].map(|id| id.to_string());
    let theirs = fs::read_to_string(&place)?.replace(&ours, &other);
    fs::write(&place, &theirs)?;
    still_paired().await?;
    assert_eq!(fs::read_to_string(&place)?, theirs);
    Ok(())
}

/// TMDB has no poster of this film and of this series.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_chosen_title_comes_back_with_a_scan(pool: PgPool) -> Result<()> {
    let films = ["Nachtzug/Nachtzug.mkv"];
    let shows = ["Hafenlichter/Season 1/Hafenlichter S01E01.mkv"];
    let scanned =
        Scanned::open(&pool, &[(Kind::Films, &films), (Kind::Series, &shows)])
            .await?;
    scanned.rest().await?;
    let open: Review = scanned.console.get(REVIEW).await;
    for (name, tmdb) in [("Nachtzug", 91961), ("Hafenlichter", 91974)] {
        let item = open.items.iter().find(|one| one.name == name);
        let decision = Decision {
            ids: vec![item.context(name)?.id.clone()],
            verdict: Verdict::Choose { tmdb },
        };
        let decided: Decided = scanned.post(DECIDE, json!(decision)).await?;
        assert_eq!((decided.done.len(), decided.refused), (1, vec![]));
    }
    scanned.rest().await?;
    let kept = TempDir::new()?;
    Keeper::start(&pool, kept.path()).await.write().await?;

    let scans = scanned.console.state.scan_control().orchestrator();
    scans.shutdown().await?;
    let pool = new_database(&pool).await?;
    Keeper::start(&pool, kept.path()).await;
    assert_eq!(count(&pool, "movie_references").await?, 0);
    assert_eq!(count(&pool, "series").await?, 0);
    let scanned = scanned.again(&pool).await?;
    scanned.scan().await?;
    let titles: Vec<(i64, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT tmdb_id, title, primary_poster_image_id FROM movie_metadata
         UNION ALL
         SELECT tmdb_id, name, primary_poster_image_id FROM series_metadata
         ORDER BY tmdb_id",
    )
    .fetch_all(&pool)
    .await?;
    let expected = [
        (91961, "Night Train Home".into(), None),
        (91974, "Harbour Lights".into(), None),
    ];
    assert_eq!(titles, expected);
    assert_eq!(count(&pool, "episode_references").await?, 1);
    let decided = format!("{REVIEW}?group=decided");
    let decided: Review = scanned.console.get(&decided).await;
    let mut why: Vec<_> = decided.items.iter().map(|one| &one.why).collect();
    why.sort_unstable();
    let expected = [
        "Harbour Lights (1974), chosen by Anna",
        "Night Train Home (1961), chosen by Anna",
    ];
    assert_eq!(why, expected);
    Ok(())
}

/// TMDB knows two films and two series with the names of the others.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_ignored_title_comes_back_with_a_scan(pool: PgPool) -> Result<()> {
    let films = ["Rocky/Rocky.mkv", "The Fall/The Fall.mkv"];
    let shows = [
        "Lantern Street/Season 1/Lantern Street S01E01.mkv",
        "The Office/Season 1/The Office S01E01.mkv",
    ];
    let scanned =
        Scanned::open(&pool, &[(Kind::Films, &films), (Kind::Series, &shows)])
            .await?;
    scanned.rest().await?;
    for group in ["doubtful", "unmatched"] {
        let open = format!("{REVIEW}?group={group}");
        let open: Review = scanned.console.get(&open).await;
        assert_eq!(open.items.len(), 2, "{group}: {open:?}");
        let ignored = Decision {
            ids: open.items.into_iter().map(|one| one.id).collect(),
            verdict: Verdict::Ignore,
        };
        let decided: Decided = scanned.post(DECIDE, json!(ignored)).await?;
        assert_eq!((decided.done.len(), decided.refused), (2, vec![]));
    }
    scanned.rest().await?;
    let kept = TempDir::new()?;
    Keeper::start(&pool, kept.path()).await.write().await?;

    let scans = scanned.console.state.scan_control().orchestrator();
    scans.shutdown().await?;
    let pool = new_database(&pool).await?;
    Keeper::start(&pool, kept.path()).await;
    let scanned = scanned.again(&pool).await?;
    scanned.scan().await?;
    let titles: Vec<i64> = sqlx::query_scalar(
        "SELECT tmdb_id FROM movie_references
         UNION ALL SELECT tmdb_id FROM series ORDER BY 1",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(titles, [1366, 91975]);
    assert_eq!(count(&pool, "episode_references").await?, 1);
    let asked = scanned.tmdb.asked.lock().unwrap().clone();
    for unknown in ["The Fall", "The Office"] {
        assert!(!asked.iter().any(|one| one.ends_with(unknown)), "{asked:?}");
    }
    let review: Review = scanned.console.get(REVIEW).await;
    let counts: Vec<_> = review.groups.iter().map(|one| one.count).collect();
    assert_eq!(counts, [0, 0, 0, 0, 4], "{review:?}");
    Ok(())
}

/// Its name does not say what it is.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_trailer_is_one_again_after_a_scan(pool: PgPool) -> Result<()> {
    let promo = "Rocky (1976) Promo.mkv";
    let there = format!("Rocky (1976)/{promo}");
    let films = ["Rocky (1976)/Rocky (1976).mkv", there.as_str()];
    let scanned = Scanned::open(&pool, &[(Kind::Films, &films)]).await?;
    scanned.rest().await?;
    let id: Uuid = sqlx::query_scalar(
        "SELECT id FROM match_decisions WHERE path LIKE '%Promo.mkv'",
    )
    .fetch_one(&pool)
    .await?;
    let decision = Decision {
        ids: vec![id.to_string()],
        verdict: Verdict::Trailer,
    };
    let decided: Decided = scanned.post(DECIDE, json!(decision)).await?;
    assert_eq!((decided.done.len(), decided.refused), (1, vec![]));
    scanned.rest().await?;
    let kept = TempDir::new()?;
    Keeper::start(&pool, kept.path()).await.write().await?;

    let scans = scanned.console.state.scan_control().orchestrator();
    scans.shutdown().await?;
    let pool = new_database(&pool).await?;
    Keeper::start(&pool, kept.path()).await;
    let scanned = scanned.again(&pool).await?;
    scanned.scan().await?;
    let trailers: Vec<(String, Option<i64>)> = sqlx::query_as(
        "SELECT file.filename, kept.tmdb_id FROM trailers kept
         JOIN media_files file ON file.id = kept.file_id",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(trailers, [(promo.to_owned(), Some(1366))]);
    assert_eq!(count(&pool, "movie_references").await?, 1);
    assert_eq!(count(&pool, "media_files").await?, 2);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn what_somebody_cleared_stays_cleared(pool: PgPool) -> Result<()> {
    let folder = TempDir::new()?;
    let path = folder.path();
    let (server, state, work) = api(&pool).await?;
    let (anna, token) =
        common::create_test_account(&server, &state, "anna").await?;
    common::create_test_account(&server, &state, "ben").await?;
    make_admin(&pool, anna).await?;
    for name in ["Films", "Series"] {
        library(&pool, name, &work.path().join(name)).await?;
    }
    let keeper = Keeper::start(&pool, path).await;
    assert_eq!(keeper.started(), &Ok(Start::Joined));
    keeper.write().await?;
    let before = read(path);

    // This server dies between the database and the files: it has nobody who
    // would write them.
    let cleared = server
        .post(v1::admin::dev::RESET_DATABASE)
        .add_header("authorization", format!("Bearer {token}"))
        .json(&ResetDatabaseRequest::clear_all_data())
        .await;
    cleared.assert_status_ok();
    assert_eq!(cleared.json::<Value>()["data"]["users_deleted"], 2);

    // The first start may come before the files were written, or after.
    for written in [vec![LIBRARIES, PEOPLE], vec![]] {
        let keeper = Keeper::start(&pool, path).await;
        assert_eq!(keeper.started(), &Ok(Start::Joined));
        assert_eq!(count(&pool, "users").await?, 0);
        assert_eq!(count(&pool, "libraries").await?, 0);
        let mut names = keeper.write().await?;
        names.sort_unstable();
        assert_eq!(names, written);
    }
    // Whoever did not mean it finds everything beside the files.
    let previous = |name| fs::read_to_string(path.join(name)).ok();
    assert_eq!(previous("libraries.previous.json"), before[1]);
    assert_eq!(previous("people.previous.json"), before[2]);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_server_that_starts_from_nothing_waits_for_its_first_administrator(
    pool: PgPool,
) -> Result<()> {
    const START: &str = "/api/v1/admin/backups/start-from-nothing";
    const SETTINGS: &str = "ferrex.toml";

    let (server, state, work) = api(&pool).await?;
    let (anna, _) =
        common::create_test_account(&server, &state, "anna").await?;
    common::create_test_account(&server, &state, "ben").await?;
    make_admin(&pool, anna).await?;
    library(&pool, "Films", &work.path().join("films")).await?;
    let installed = Installed::new(&pool, work.path())?;
    let folder = &installed.folder;
    let [people, libraries] = [PEOPLE, LIBRARIES].map(|one| folder.join(one));
    let every = "[scanning.watch]\nevery = \"5m\"\n";
    fs::write(folder.join(SETTINGS), every)?;
    let mut running = installed.start().await?;
    let url = running.url.clone();
    soon(&people, |all| all["accounts"][1] != json!(null)).await?;
    soon(&libraries, |all| all["libraries"][0] != json!(null)).await?;
    let machine = || {
        [SERVER, SETTINGS].map(|one| fs::read_to_string(folder.join(one)).ok())
    };
    let before = machine();
    let post = async |path: &str, token: &str, body: Value| {
        let ask = reqwest::Client::new().post(format!("{url}{path}"));
        ask.bearer_auth(token).json(&body).send().await
    };

    // Ben needs the right to do it, and has to see everything that goes.
    let ben = sign_in(&url, "ben").await?;
    assert_eq!(post(START, &ben, json!(null)).await?.status(), 403);
    sqlx::raw_sql(
        "UPDATE account_content_policies SET all_libraries = false;
         INSERT INTO user_permissions (user_id, permission_id, granted)
         SELECT u.id, p.id, true FROM users u, permissions p
         WHERE u.username = 'ben' AND p.name = 'server:reset_database';",
    )
    .execute(&pool)
    .await?;
    assert_eq!(post(START, &ben, json!(null)).await?.status(), 403);
    let check = get(&url, v1::admin::dev::RESET_CHECK, &ben).await?;
    assert_eq!(check["data"]["can_reset"], false);
    sqlx::raw_sql("UPDATE account_content_policies SET all_libraries = true")
        .execute(&pool)
        .await?;

    // Without a backup it stays as it is.
    let backups = folder.join("backups");
    fs::write(&backups, "in the way")?;
    let refused = post(START, &ben, json!(null)).await?;
    assert_eq!(refused.status(), 507);
    let why = refused.text().await?;
    assert!(why.contains("Nothing was deleted"), "{why}");
    assert_eq!(count(&pool, "users").await?, 2);
    assert_ne!(parsed(&people)?["accounts"][1], json!(null));
    fs::remove_file(&backups)?;

    let done = post(START, &ben, json!(null)).await?.error_for_status()?;
    let done: Value = done.json().await?;
    let done = &done["data"];
    assert_eq!(done["had"]["people"], 2);
    assert_eq!(done["had"]["libraries"], 1);
    // The record of changes is what outlives it, and it names who did it.
    let recorded: (String, String, Value) = sqlx::query_as(
        "SELECT actor_name, summary, before FROM server_changes \
         WHERE action = 'server.reset' AND actor_id IS NULL",
    )
    .fetch_one(&pool)
    .await?;
    let name = done["backup"].as_str().context("no backup")?;
    let said = format!(
        "Deleted every account and library. The backup {name} has them"
    );
    assert_eq!(recorded, ("ben".into(), said, done["had"].clone()));

    // It starts again by itself. What belongs to the machine is as it was.
    let code = running.setup_code().await?;
    running.comes_up().await?;
    assert_eq!(parsed(&people)?["accounts"], json!([]));
    assert_eq!(parsed(&libraries)?["libraries"], json!([]));
    for name in ["people", "libraries", "matches"] {
        let name = format!("{name}.previous.json");
        assert!(!folder.join(&name).exists(), "{name}");
    }
    assert_eq!(machine(), before);
    let setup = get(&url, v1::setup::STATUS, "").await?;
    assert_eq!(setup["data"]["needs_setup"], true);
    assert!(get(&url, v1::users::CURRENT, &ben).await.is_err());

    let setup = async |path: &str, body: Value| -> Result<Value> {
        let answer = post(path, "", body).await?;
        let answer: Value = answer.error_for_status()?.json().await?;
        Ok(answer["data"].clone())
    };
    let device = json!({"device_name": "Browser"});
    let claim = setup(v1::setup::CLAIM_START, device).await?;
    let claim = json!({"claim_code": claim["claim_code"]});
    let claim = setup(v1::setup::CLAIM_CONFIRM, claim).await?;
    let first = json!({
        "username": "clara",
        "display_name": "Clara",
        "password": "Setup-Fixture-9!first",
        "setup_token": code,
        "claim_token": claim["claim_token"],
    });
    let clara = setup(v1::setup::CREATE_ADMIN, first).await?;
    let clara = clara["access_token"].as_str().context("no token")?;
    soon(&people, |all| all["accounts"][0]["username"] == "clara").await?;

    // Whoever did not mean it can bring everything back.
    let seen = get(&url, "/api/v1/admin/backups", clara).await?;
    let backup = &seen["data"]["list"][0];
    assert_eq!(backup["name"], done["backup"]);
    assert_eq!(backup["holds"], done["had"]);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn files_that_cannot_be_put_back_change_nothing_and_stay(
    pool: PgPool,
) -> Result<()> {
    type Expected = fn(&Trouble) -> bool;

    let folder = TempDir::new()?;
    let path = folder.path();
    person(&pool, "anna").await?;
    library(&pool, "Films", &path.join("films")).await?;
    let keeper = Keeper::start(&pool, path).await;
    keeper.write().await?;
    let id = server_id(&pool).await?.to_string();
    let [server, libraries, people, matches] = read(path).map(Option::unwrap);

    let damaged: Expected =
        |trouble| matches!(trouble, Trouble::Damaged { .. });
    let cases: [(&str, Option<String>, Expected); 7] = [
        // A disk lost the end of it.
        (PEOPLE, Some(people[..people.len() / 2].into()), damaged),
        (SERVER, Some(String::new()), damaged),
        // A newer server wrote what this one does not know.
        (
            LIBRARIES,
            Some(libraries.replace("auto_scan", "scans_by_itself")),
            damaged,
        ),
        (
            LIBRARIES,
            Some(libraries.replace("\"version\": 1", "\"version\": 2")),
            |trouble| matches!(trouble, Trouble::Version { version: 2, .. }),
        ),
        (
            SERVER,
            None,
            |trouble| matches!(trouble, Trouble::Missing(path) if path.ends_with(SERVER)),
        ),
        (
            PEOPLE,
            Some(people.replace(&id, &Uuid::new_v4().to_string())),
            |trouble| matches!(trouble, Trouble::OtherServer(_)),
        ),
        // The database refuses it when half of the rest is in already.
        (
            LIBRARIES,
            Some(libraries.replace("\"movies\"", "\"tapes\"")),
            |trouble| matches!(trouble, Trouble::Database(_)),
        ),
    ];
    let pool = new_database(&pool).await?;
    let new_id = server_id(&pool).await?;
    for (name, content, expected) in cases {
        let all = [&server, &libraries, &people, &matches];
        for (name, content) in FILES.iter().zip(all) {
            fs::write(path.join(name), content)?;
        }
        match content {
            Some(content) => fs::write(path.join(name), content)?,
            None => fs::remove_file(path.join(name))?,
        }
        let before = read(path);

        let keeper = Keeper::start(&pool, path).await;
        let trouble = keeper.trouble().context("it was put back")?;
        assert!(expected(&trouble), "{name}: {trouble}");
        assert_eq!(keeper.started(), &Err(trouble.clone()));
        for table in ["users", "libraries", "roles", "kept_outside"] {
            assert_eq!(count(&pool, table).await?, 0, "{table} after {name}");
        }
        assert_eq!(server_id(&pool).await?, new_id);

        // Nothing is written now, nor after somebody set the server up anew.
        assert_eq!(keeper.write().await, Err(trouble));
        keeper.run(CancellationToken::new()).await;
        assert_eq!(read(path), before);
    }

    let stranger = person(&pool, "stranger").await?;
    let before = read(path);
    let keeper = Keeper::start(&pool, path).await;
    assert!(keeper.started().is_err() && keeper.write().await.is_err());
    assert_eq!(read(path), before);

    // Once they are in order, and nobody lives there yet, they are put back.
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(stranger)
        .execute(&pool)
        .await?;
    fs::write(path.join(LIBRARIES), libraries)?;
    let keeper = Keeper::start(&pool, path).await;
    let restored = Start::Restored {
        accounts: 1,
        libraries: 1,
    };
    assert_eq!(keeper.started(), &Ok(restored));
    assert_eq!(server_id(&pool).await?.to_string(), id);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_folder_that_arrives_later_is_put_back_but_never_written_over(
    pool: PgPool,
) -> Result<()> {
    // The files of another server.
    let old = TempDir::new()?;
    person(&pool, "anna").await?;
    let id = server_id(&pool).await?;
    Keeper::start(&pool, old.path()).await.write().await?;
    let files = read(old.path());

    // This one was started without them, because their share was not there.
    let pool = new_database(&pool).await?;
    let folder = TempDir::new()?;
    let keeper = Keeper::start(&pool, folder.path()).await;
    assert_eq!(keeper.started(), &Ok(Start::Joined));
    keeper.write().await?;
    let stranger = person(&pool, "stranger").await?;

    let keeper = Keeper::start(&pool, old.path()).await;
    let trouble = keeper.write().await.unwrap_err();
    assert!(matches!(trouble, Trouble::OtherServer(_)), "{trouble}");
    // Nor is this one emptied beside them. If it died in the middle, it would
    // come back with the accounts of the other.
    let (_server, state, _work) = api(&pool).await?;
    let state = state.with_keeper(Some(keeper));
    let start = nothing::start_from_nothing(&state, Author::default());
    let refused = start.await.unwrap_err();
    assert!(matches!(refused, Refused::Files(_)), "{refused}");
    assert_eq!(count(&pool, "users").await?, 1);
    assert_eq!(read(old.path()), files);

    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(stranger)
        .execute(&pool)
        .await?;
    let keeper = Keeper::start(&pool, old.path()).await;
    assert!(matches!(keeper.started(), Ok(Start::Restored { .. })));
    assert_eq!(server_id(&pool).await?, id);

    // The database is replaced under a server that goes on running.
    sqlx::raw_sql("DELETE FROM users; DELETE FROM kept_outside")
        .execute(&pool)
        .await?;
    assert_eq!(keeper.write().await, Err(Trouble::Replaced));
    assert_eq!(read(old.path()), files);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn only_what_changed_is_written(pool: PgPool) -> Result<()> {
    let folder = TempDir::new()?;
    let path = folder.path();
    let mut people = Vec::new();
    for name in ["anna", "ben", "carl"] {
        people.push(person(&pool, name).await?);
    }
    let films = library(&pool, "Films", &path.join("films")).await?;
    let keeper = Keeper::start(&pool, path).await;
    assert_eq!(keeper.write().await?.len(), 4);
    assert_eq!(keeper.write().await, Ok(Vec::new()));

    // An older server did not have this file.
    fs::remove_file(path.join(MATCHES))?;
    assert_eq!(keeper.write().await, Ok(vec![MATCHES]));

    // A scan and a sign-in leave their traces in the database only.
    sqlx::raw_sql(
        "UPDATE libraries SET last_scan = now(), updated_at = now();
         UPDATE users SET last_login = now(), failed_login_attempts = 2;",
    )
    .execute(&pool)
    .await?;
    assert_eq!(keeper.write().await, Ok(Vec::new()));

    // One after the other, as in the console. What was there before the first
    // one went is what somebody may want back.
    let before = fs::read_to_string(path.join(PEOPLE))?;
    for account in people {
        sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(account)
            .execute(&pool)
            .await?;
        assert_eq!(keeper.write().await, Ok(vec![PEOPLE]));
    }
    let previous = fs::read_to_string(path.join("people.previous.json"))?;
    assert_eq!(previous, before);
    assert!(!path.join("libraries.previous.json").exists());

    // The database knows better than a damaged file.
    fs::write(path.join(LIBRARIES), "{")?;
    assert_eq!(keeper.write().await, Ok(vec![LIBRARIES]));
    let kept = parsed(&path.join(LIBRARIES))?;
    assert_eq!(kept["libraries"][0]["id"], json!(films));

    #[cfg(unix)]
    for file in fs::read_dir(path)? {
        use std::os::unix::fs::PermissionsExt;
        let file = file?;
        let about = file.metadata()?;
        if about.is_file() {
            let mode = about.permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{:?}", file.file_name());
        }
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_change_by_plain_sql_reaches_the_files_or_somebody_is_told(
    pool: PgPool,
) -> Result<()> {
    let work = TempDir::new()?;
    let anna = person(&pool, "anna").await?;
    let keeper = Keeper::start(&pool, work.path()).await;
    assert_eq!(keeper.started(), &Ok(Start::Joined));

    // Something is in the way of the folder. That is no reason to give up.
    let folder = work.path().join("home");
    fs::write(&folder, "")?;
    let keeper = Keeper::start(&pool, &folder).await;
    let stop = CancellationToken::new();
    let running = tokio::spawn(keeper.clone().run(stop.clone()));
    until(|| keeper.trouble().is_some()).await?;
    fs::remove_file(&folder)?;
    library(&pool, "Films", &work.path().join("films")).await?;
    let people = folder.join(PEOPLE);
    soon(&people, |all| all["accounts"][0]["id"] == json!(anna)).await?;
    soon(&folder.join(LIBRARIES), |all| {
        all["libraries"][0]["name"] == "Films"
    })
    .await?;
    until(|| keeper.trouble().is_none()).await?;

    // A connection that breaks is made anew, and nothing is missed.
    let ended: i64 = sqlx::query_scalar(
        "SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity
         WHERE datname = current_database() AND query LIKE 'LISTEN%'",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(ended, 1);
    sqlx::query("UPDATE users SET display_name = 'Anna B.'")
        .execute(&pool)
        .await?;
    soon(&people, |all| {
        all["accounts"][0]["display_name"] == "Anna B."
    })
    .await?;

    // Whoever looks after the server is told what cannot be written. Once it
    // is repaired, they need not wait until the server tries again by itself.
    let way = folder.join("people.new");
    fs::create_dir(&way)?;
    sqlx::query("UPDATE users SET display_name = 'Anna C.'")
        .execute(&pool)
        .await?;
    until(|| keeper.trouble().is_some()).await?;
    let (_server, state, _work) = api(&pool).await?;
    let state = state.with_keeper(Some(keeper));
    tokio::spawn(needs::watch(state.clone(), stop.clone()));
    let told = async || {
        state.needs().look_again().await;
        let mut all = state.needs().list(|_| true).into_iter();
        all.find(|need| need.key.starts_with("kept:"))
    };
    let why = told().await.context("nobody is told")?.detail;
    assert!(why.contains("people.json cannot be written"), "{why}");
    fs::remove_dir(&way)?;
    let repaired = Instant::now();
    while told().await.is_some() {
        assert!(repaired.elapsed() < Duration::from_secs(20), "still told");
    }
    assert_eq!(parsed(&people)?["accounts"][0]["display_name"], "Anna C.");
    stop.cancel();
    timeout(Duration::from_secs(5), running).await??;
    Ok(())
}

/// Runs what cannot run in a database that somebody is connected to.
async fn from_outside(
    database: &PgConnectOptions,
    statement: &str,
) -> Result<()> {
    let other = database.clone().database("postgres");
    let mut other = PgConnection::connect_with(&other).await?;
    sqlx::query(statement).execute(&mut other).await?;
    Ok(())
}

/// Copies the database, as a backup does.
async fn copy(database: &PgConnectOptions) -> Result<PgConnectOptions> {
    let name = database.get_database().context("no name")?;
    let copy = format!("keep_{}", Uuid::new_v4().simple());
    let create = format!("CREATE DATABASE {copy} TEMPLATE \"{name}\"");
    // On a busy machine, connections that were closed take a while to go.
    let mut tries = 1;
    while let Err(error) = from_outside(database, &create).await {
        ensure!(tries < 6, error);
        tries += 1;
    }
    // The settings of a database are not copied.
    let schemas = [("search_path", "ferrex,public")];
    Ok(database.clone().database(&copy).options(schemas))
}

/// The revisions that clients compare.
async fn revisions(pool: &PgPool, account: Uuid) -> Result<(i64, i64)> {
    Ok(sqlx::query_as(
        "SELECT p.revision, s.corpus_revision
         FROM ferrex.account_content_policies p, ferrex.content_access_server s
         WHERE p.account_id = $1",
    )
    .bind(account)
    .fetch_one(pool)
    .await?)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_database_from_a_backup_catches_up_with_the_files(
    options: PgPoolOptions,
    database: PgConnectOptions,
) -> Result<()> {
    let folder = TempDir::new()?;
    let path = folder.path();

    // Yesterday, when the backup was made.
    let pool = options.clone().connect_with(database.clone()).await?;
    let anna = person(&pool, "anna").await?;
    let ben = person(&pool, "ben").await?;
    let carl = person(&pool, "carl").await?;
    let films = library(&pool, "Films", &path.join("films")).await?;
    let series = library(&pool, "Series", &path.join("series")).await?;
    let old = library(&pool, "Old", &path.join("old")).await?;
    let film = Uuid::new_v4();
    sqlx::raw_sql(&format!(
        "INSERT INTO user_credentials (user_id, password_hash)
         SELECT id, 'yesterday' FROM users;
         UPDATE users SET email = 'us@example.org' WHERE id = '{anna}';
         INSERT INTO permissions (name, category) VALUES ('watch', 'media');
         INSERT INTO roles (name) VALUES ('kids');
         INSERT INTO user_roles (user_id, role_id)
         SELECT '{ben}', id FROM roles WHERE name = 'kids';
         INSERT INTO libraries (name, library_type, paths, private_owner_id)
         VALUES ('Home', 'personal_videos', ARRAY['/home videos'], '{anna}');
         UPDATE libraries SET last_scan = '2026-01-02 03:04:05+00';
         INSERT INTO media_files (id, library_id, media_id, media_type,
             file_path, filename, file_size)
         VALUES ('{film}', '{films}', '{film}', 'movie', '/films/one.mkv',
             'one.mkv', 1);
         INSERT INTO movie_references
             (id, library_id, file_id, tmdb_id, title, batch_id)
         VALUES ('{film}', '{films}', '{film}', 1, 'One', 1);
         INSERT INTO auth_sessions (user_id, session_token_hash, expires_at)
         SELECT id, encode(digest(username::text, 'sha256'), 'hex'),
             now() + interval '1 day' FROM users;
         INSERT INTO user_watch_progress (user_id, position, duration,
             last_watched, updated_at, media_uuid, media_type)
         SELECT id, 60, 5400, 1, 1, '{film}', 0 FROM users;
         INSERT INTO match_verdicts (library_id, place, path, verdict,
             subject, tmdb_id, before, decided_by)
         SELECT '{films}', name, '/films/' || name, 'choose', 'film', 1,
             '{{}}', '{carl}'
         FROM unnest(ARRAY['one.mkv', 'two.mkv', 'three.mkv']) AS name;"
    ))
    .execute(&pool)
    .await?;
    Keeper::start(&pool, path).await.write().await?;
    pool.close().await;
    let backup = copy(&database).await?;

    // Today. Names, folders and an address go from one to another.
    let pool = options.connect_with(database.clone()).await?;
    sqlx::raw_sql(&format!(
        "UPDATE user_credentials SET password_hash = 'today'
         WHERE user_id = '{anna}';
         UPDATE users SET display_name = 'Anna B.', email = NULL
         WHERE id = '{anna}';
         UPDATE users SET email = 'us@example.org' WHERE id = '{ben}';
         DELETE FROM users WHERE id = '{carl}';
         INSERT INTO users (username, display_name) VALUES ('dora', 'Dora');
         INSERT INTO user_credentials (user_id, password_hash)
         SELECT id, 'today' FROM users WHERE username = 'dora';
         UPDATE roles SET name = 'children' WHERE name = 'kids';
         INSERT INTO role_permissions (role_id, permission_id)
         SELECT r.id, p.id FROM roles r, permissions p
         WHERE r.name = 'children' AND p.name = 'watch';
         UPDATE account_content_policies
         SET all_libraries = false, revision = revision + 1
         WHERE account_id = '{ben}';
         INSERT INTO account_library_grants VALUES ('{ben}', '{films}');
         DELETE FROM match_verdicts WHERE place = 'one.mkv';
         UPDATE match_verdicts SET tmdb_id = 2, decided_at = now()
         WHERE place = 'two.mkv';
         INSERT INTO match_verdicts (library_id, place, path, verdict)
         VALUES ('{films}', 'four.mkv', '/films/four.mkv', 'ignore');
         DELETE FROM libraries WHERE id = '{old}';
         INSERT INTO libraries (name, library_type, paths)
         VALUES ('New', 'tvshows', ARRAY['/new']);
         INSERT INTO private_library_members
         SELECT id, '{anna}', '{ben}' FROM libraries WHERE name = 'Home';
         UPDATE libraries SET name = 'Between' WHERE id = '{films}';
         UPDATE libraries SET name = 'Films' WHERE id = '{series}';
         UPDATE libraries SET name = 'Series', paths = ARRAY['/elsewhere'],
             auto_scan = false
         WHERE id = '{films}';"
    ))
    .execute(&pool)
    .await?;
    Keeper::start(&pool, path).await.write().await?;
    let today = read(path);
    let seen = revisions(&pool, ben).await?;
    pool.close().await;

    // The database is lost, and yesterday's comes back.
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect_with(backup.clone())
        .await?;
    keep::files_are_newer(&pool).await?;
    let keeper = Keeper::start(&pool, path).await;
    let caught_up = Start::CaughtUp {
        accounts: 3,
        libraries: 4,
    };
    assert_eq!(keeper.started(), &Ok(caught_up));
    // It has what the files have, or they would have to change.
    assert_eq!(keeper.write().await, Ok(Vec::new()));
    assert_eq!(read(path), today);
    let now = revisions(&pool, ben).await?;
    assert!(now.0 > seen.0 && now.1 > seen.1, "{now:?} after {seen:?}");

    // Only what is still the same can be undone exactly.
    let back: Vec<(String, bool)> = sqlx::query_as(
        "SELECT place, before IS NOT NULL FROM match_verdicts ORDER BY 1",
    )
    .fetch_all(&pool)
    .await?;
    let back: Vec<_> = back
        .iter()
        .map(|(place, exact)| (&**place, *exact))
        .collect();
    let expected =
        [("four.mkv", false), ("three.mkv", true), ("two.mkv", false)];
    assert_eq!(back, expected);

    // What the files know nothing about is as it was yesterday.
    let who: Vec<String> = sqlx::query_scalar(
        "SELECT u.username::text FROM users u
         JOIN user_watch_progress w ON w.user_id = u.id
         JOIN auth_sessions s ON s.user_id = u.id ORDER BY 1",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(who, ["anna", "ben"]);
    let titles: Vec<Uuid> = sqlx::query_scalar(
        "SELECT l.id FROM libraries l
         JOIN movie_references m ON m.library_id = l.id
         WHERE l.last_scan = '2026-01-02 03:04:05+00'",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(titles, [films]);

    // From here on the database counts again.
    let keeper = Keeper::start(&pool, path).await;
    assert_eq!(keeper.started(), &Ok(Start::Joined));
    pool.close().await;
    let copy = backup.get_database().context("no name")?;
    // PostgreSQL may still be closing a connection to it.
    from_outside(&database, &format!("DROP DATABASE {copy} WITH (FORCE)")).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn newer_files_wait_until_they_can_be_used(pool: PgPool) -> Result<()> {
    let folder = TempDir::new()?;
    let people = folder.path().join(PEOPLE);
    person(&pool, "anna").await?;
    Keeper::start(&pool, folder.path()).await.write().await?;
    let today = fs::read_to_string(&people)?;
    sqlx::query("UPDATE users SET display_name = 'yesterday'")
        .execute(&pool)
        .await?;
    let name = "SELECT display_name FROM users";

    keep::files_are_newer(&pool).await?;
    fs::write(&people, &today[..today.len() / 2])?;
    let keeper = Keeper::start(&pool, folder.path()).await;
    let trouble = keeper.trouble().context("it was used")?;
    assert!(matches!(trouble, Trouble::Damaged { .. }), "{trouble}");
    assert_eq!(keeper.write().await, Err(trouble));
    let had: String = sqlx::query_scalar(name).fetch_one(&pool).await?;
    assert_eq!(had, "yesterday");

    // The operator puts the file back and restarts, as the log says. Nobody
    // has to know any more which side is newer.
    fs::write(&people, &today)?;
    let keeper = Keeper::start(&pool, folder.path()).await;
    let caught_up = Start::CaughtUp {
        accounts: 1,
        libraries: 0,
    };
    assert_eq!(keeper.started(), &Ok(caught_up));
    let has: String = sqlx::query_scalar(name).fetch_one(&pool).await?;
    assert_eq!(has, "anna");
    assert_eq!(fs::read_to_string(&people)?, today);
    Ok(())
}

/// The columns of every table that is kept, and those that are left out on
/// purpose: what a scan or a sign-in leaves behind, what only means something
/// inside one database, and revisions, which begin anew.
const COLUMNS: [(&str, &str, &str); 14] = [
    (
        "content_access_server",
        "server_id",
        "singleton corpus_revision",
    ),
    (
        "libraries",
        "id name library_type paths scan_interval_minutes enabled created_at \
         auto_scan watch_for_changes analyze_on_scan max_retry_attempts \
         movie_ref_batch_size private_owner_id anime_profile anime_lookup music_lookup",
        "last_scan updated_at",
    ),
    (
        "broadcast_roots",
        "library_id origin episodic",
        "everyone audience",
    ),
    (
        "private_library_members",
        "library_id account_id",
        "owner_id",
    ),
    (
        "users",
        "id username display_name created_at avatar_url is_active email \
         preferences",
        "updated_at last_login failed_login_attempts is_locked locked_until",
    ),
    (
        "user_credentials",
        "user_id password_hash pin_hash pin_client_salt pin_updated_at \
         totp_secret totp_last_step recovery_hashes oidc_issuer oidc_subject oidc_link",
        "updated_at",
    ),
    ("user_roles", "user_id role_id granted_by granted_at", ""),
    (
        "user_permissions",
        "user_id permission_id granted granted_by granted_at reason",
        "",
    ),
    ("roles", "id name description is_system created_at", ""),
    ("permissions", "name category description", "id created_at"),
    ("role_permissions", "role_id permission_id", "granted_at"),
    (
        "account_content_policies",
        "account_id all_libraries updated_at updated_by",
        "revision",
    ),
    ("account_library_grants", "account_id library_id", ""),
    (
        "match_verdicts",
        "library_id place verdict subject tmdb_id title year says file_size \
         file_modified was decided_by decided_at",
        "id path before",
    ),
];

/// Whether a statement wakes the server to write files.
async fn wakes(
    pool: &PgPool,
    listener: &mut PgListener,
    statement: &str,
) -> Result<bool> {
    sqlx::query(statement).execute(pool).await?;
    sqlx::query("NOTIFY test_end").execute(pool).await?;
    let mut woken = false;
    loop {
        let told = timeout(Duration::from_secs(10), listener.recv()).await??;
        if told.channel() == "test_end" {
            return Ok(woken);
        }
        woken = true;
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn every_column_is_kept_or_left_out_on_purpose(
    pool: PgPool,
) -> Result<()> {
    let mut listener = PgListener::connect_with(&pool).await?;
    listener.listen_all(["ferrex_kept", "test_end"]).await?;
    for (table, kept, left_out) in COLUMNS {
        let kept: Vec<&str> = kept.split_whitespace().collect();
        let left_out: Vec<&str> = left_out.split_whitespace().collect();
        let mut known = [&kept[..], &left_out[..]].concat();
        known.sort_unstable();
        let mut found: Vec<String> = sqlx::query_scalar(
            "SELECT column_name::text FROM information_schema.columns
             WHERE table_schema = 'ferrex' AND table_name = $1",
        )
        .bind(table)
        .fetch_all(&pool)
        .await?;
        found.sort_unstable();
        assert_eq!(
            found, known,
            "Keep a new column of {table} in infra/keep and add it to the \
             trigger kept_changed, or add it here if a new database can do \
             without it."
        );

        let update = |column: &str| {
            format!("UPDATE ferrex.{table} SET {column} = {column} WHERE false")
        };
        let wake = |statement: String| (statement, true);
        let mut statements: Vec<_> =
            kept.iter().map(|column| wake(update(column))).collect();
        statements
            .push(wake(format!("DELETE FROM ferrex.{table} WHERE false")));
        // The database makes the id of a match by itself.
        let columns: Vec<_> = found
            .iter()
            .map(String::as_str)
            .filter(|column| (table, *column) != ("match_verdicts", "id"))
            .collect();
        let columns = columns.join(", ");
        statements.push(wake(format!(
            "INSERT INTO ferrex.{table} ({columns})
             SELECT {columns} FROM ferrex.{table} WHERE false"
        )));
        // These change all the time.
        if matches!(
            table,
            "content_access_server" | "libraries" | "broadcast_roots" | "users"
        ) {
            let quiet = left_out.iter().map(|column| (update(column), false));
            statements.extend(quiet);
        }
        for (statement, expected) in statements {
            let woken = wakes(&pool, &mut listener, &statement).await?;
            assert_eq!(woken, expected, "{statement}");
        }
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_keeps_the_anime_profile_and_only_reapplies_an_unchanged_local_decision(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::types::catalog::{
            LibraryFamily, LocalCorrection, LocalRevision, RegisterLibrary,
            ReviewLocal, ReviewLocalRequest,
        },
        database::{
            repositories::{
                catalog::{CatalogFeatures, PostgresCatalogRepository},
                content_access::PostgresContentAccessRepository,
            },
            repository_ports::content_access::ContentAccessRepository,
        },
        domain::scan::{
            actors::folder::ScannerFileFilterPolicy, catalog::MediaTools,
            orchestration::catalog::CatalogScanner,
        },
    };
    let dir = TempDir::new()?;
    let base = dir.path().canonicalize()?;
    let folder = base.join("animation");
    fs::create_dir(&folder)?;
    let generate = |name: &str, duration: u8| -> Result<()> {
        let output = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg(format!("color=black:size=80x60:rate=1:duration={duration}"))
            .args(["-an", "-c:v", "mjpeg", "-threads", "1"])
            .arg(folder.join(name))
            .output()?;
        ensure!(output.status.success(), "could not create synthetic clip");
        Ok(())
    };
    generate("Example - 01.avi", 12)?;
    generate("Example - 02.avi", 12)?;
    generate("Example - 03.avi", 12)?;
    generate("Example - 04.avi", 12)?;
    generate("Example - 05.avi", 12)?;
    let user = person(&pool, "watcher").await?;
    let ordinary = library(&pool, "Films", &base.join("other")).await?;
    sqlx::query("UPDATE libraries SET anime_profile=true WHERE id=$1")
        .bind(ordinary)
        .execute(&pool)
        .await?;
    let catalog = |db: &PgPool| {
        PostgresCatalogRepository::new(db.clone()).with_features(
            CatalogFeatures {
                anime: true,
                ..Default::default()
            },
        )
    };
    let authorized =
        |db: &PgPool| PostgresContentAccessRepository::new(db.clone());
    let scan = |db: &PgPool| {
        CatalogScanner::new(
            catalog(db),
            ScannerFileFilterPolicy::default(),
            MediaTools::default(),
            Duration::ZERO,
        )
    };
    let repo = catalog(&pool);
    let corpus = authorized(&pool).resolve_corpus(user).await?;
    let library = repo
        .register(
            &corpus,
            &base,
            &RegisterLibrary {
                name: "Animation".into(),
                family: LibraryFamily::MixedVideo,
                roots: vec!["animation".into()],
                watch_for_changes: false,
            },
        )
        .await?
        .id;
    let corpus = authorized(&pool).resolve_corpus(user).await?;
    scan(&pool)
        .full(&repo.scan_source(&corpus, library).await?)
        .await?;
    let find = ReviewLocalRequest {
        library: library.0,
        action: ReviewLocal::Find {
            query: String::new(),
            after: None,
            edited: false,
        },
    };
    let rows = repo.review_local(&corpus, &find).await?.entries;
    assert_eq!(rows.len(), 5);
    let plain = rows
        .iter()
        .filter(|r| {
            r.filename.ends_with("03.avi") || r.filename.ends_with("05.avi")
        })
        .map(|row| row.target.clone())
        .collect();
    let feature = rows
        .iter()
        .find(|r| r.filename.ends_with("04.avi"))
        .unwrap()
        .target
        .clone();
    assert!(rows.iter().all(|r| r.awaiting_review));
    repo.review_local(
        &corpus,
        &ReviewLocalRequest {
            library: library.0,
            action: ReviewLocal::Revise {
                targets: plain,
                commit: true,
                revision: LocalRevision::Publish,
            },
        },
    )
    .await?;
    repo.review_local(
        &corpus,
        &ReviewLocalRequest {
            library: library.0,
            action: ReviewLocal::Revise {
                targets: vec![feature],
                commit: true,
                revision: LocalRevision::Change(Box::new(LocalCorrection {
                    film: Some(true),
                    title: Some("Feature".into()),
                    ..Default::default()
                })),
            },
        },
    )
    .await?;
    repo.review_local(
        &corpus,
        &ReviewLocalRequest {
            library: library.0,
            action: ReviewLocal::Revise {
                targets: rows
                    .into_iter()
                    .filter(|r| {
                        r.filename.ends_with("01.avi")
                            || r.filename.ends_with("02.avi")
                    })
                    .map(|r| r.target)
                    .collect(),
                commit: true,
                revision: LocalRevision::Change(Box::new(LocalCorrection {
                    volume: Some(7),
                    ..Default::default()
                })),
            },
        },
    )
    .await?;
    // Seed a complete scanner audit row without making a network request.
    use ferrex_core::api::types::catalog::ReleaseMatch;
    let evidence = ReleaseMatch::TmdbEpisode {
        series: 91,
        id: 711,
        season: 7,
        number: 1,
    };
    let updated=sqlx::query("UPDATE catalog_review_sources r SET verified_with_id=false,
        correction=jsonb_set(r.correction,'{catalog_match}',$2)
        FROM catalog_local_bindings b JOIN catalog_assets a ON a.library_id=b.library_id AND a.id=b.asset_id
        WHERE r.library_id=$1 AND r.library_id=b.library_id AND r.item_id=b.item_id
          AND a.relative_path LIKE '%01.avi' AND approved_evidence IS NOT NULL")
        .bind(library.0).bind(serde_json::to_value(evidence)?).execute(&pool).await?;
    assert_eq!(updated.rows_affected(), 1);
    sqlx::query(
        "UPDATE libraries SET anime_lookup='review_artwork' WHERE id=$1",
    )
    .bind(library.0)
    .execute(&pool)
    .await?;
    let backup = TempDir::new()?;
    Keeper::start(&pool, backup.path()).await.write().await?;
    let saved: Value =
        serde_json::from_slice(&fs::read(backup.path().join(MATCHES))?)?;
    assert_eq!(
        saved["local"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["verified_with_id"] == false)
            .count(),
        1
    );
    assert_eq!(
        saved["local"].as_array().context("local decisions")?.len(),
        5
    );
    generate("Example - 02.avi", 20)?;
    fs::write(
        folder.join("Example - 05.ferrex.json"),
        br#"{"title":"Changed","episode":"5"}"#,
    )?;
    let pool = new_database(&pool).await?;
    let keep = Keeper::start(&pool, backup.path()).await;
    assert!(
        sqlx::query_scalar::<_, bool>(
            "SELECT anime_profile FROM libraries WHERE id=$1"
        )
        .bind(ordinary)
        .fetch_one(&pool)
        .await?
    );
    assert_eq!(count(&pool, "catalog_deferred_matches").await?, 5);
    let policy: String =
        sqlx::query_scalar("SELECT anime_lookup FROM libraries WHERE id=$1")
            .bind(library.0)
            .fetch_one(&pool)
            .await?;
    assert_eq!(policy, "review_artwork");
    keep.write().await?;
    let corpus = authorized(&pool).resolve_corpus(user).await?;
    let input = catalog(&pool).scan_source(&corpus, library).await?;
    scan(&pool).full(&input).await?;
    let rows = catalog(&pool).review_local(&corpus, &find).await?.entries;
    assert_eq!(rows.len(), 5);
    for row in rows {
        let feature = row.filename.ends_with("04.avi");
        assert_eq!(
            row.verified_with_id,
            row.filename.ends_with("01.avi").then_some(false)
        );
        assert_eq!(row.corrected, row.filename.ends_with("01.avi") || feature);
        assert_eq!(
            row.awaiting_review,
            row.filename.ends_with("02.avi")
                || row.filename.ends_with("05.avi")
        );
        if feature {
            let kind: String = sqlx::query_scalar("SELECT kind FROM catalog_items WHERE library_id=$1 AND id=$2 AND title='Feature'")
                .bind(library.0).bind(row.target.id).fetch_one(&pool).await?;
            assert_eq!(
                kind,
                ferrex_core::api::types::catalog::ItemKind::Movie.code()
            );
        } else if row.corrected {
            assert!(
                row.current.contains("S7 E1") || row.current.contains("S7 E01")
            );
        }
    }
    assert_eq!(count(&pool, "catalog_deferred_matches").await?, 2);
    let stable = scan(&pool).full(&input).await?;
    assert_eq!((stable.unchanged, stable.awaiting_review), (3, 2));
    keep.write().await?;
    Ok(())
}
