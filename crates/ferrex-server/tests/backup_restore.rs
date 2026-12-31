//! A backup has everything, and a restore brings all of it back or changes
//! nothing.

use anyhow::Result;
use ferrex_console::{
    backup::{Backup, Holds, Why},
    connections::{May, WantedKey},
    health::Weight,
};
use ferrex_core::{
    MIGRATOR,
    domain::server_changes::{Author, Change, Target},
};
use ferrex_server::infra::{
    backup::{
        self, Backups, Made, News, Places, archive, missed, nothing,
        restore_next,
    },
    config::{
        AuthConfig,
        store::{self, Store},
    },
    connections::Connections,
};
use serde_json::json;
use sqlx::{PgPool, migrate::Migrator};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    time::Duration,
};
use tempfile::TempDir;
use uuid::Uuid;

#[path = "fixtures/home_rows.rs"]
#[allow(dead_code)]
mod home;

/// One of everything that nobody can find out again.
async fn fill(pool: &PgPool) -> Result<()> {
    let libraries = home::Libraries::new();
    home::seed(pool, libraries, 40, 6, false).await?;
    let [anna, collection, channel] = [(); 3].map(|()| Uuid::now_v7());
    sqlx::query(
        "INSERT INTO users(id, username, display_name, preferences) \
         VALUES ($1, 'anna', E'Änna\\t\"\\\\N\"\\n2', '{\"a\": [1, null]}')",
    )
    .bind(anna)
    .execute(pool)
    .await?;
    home::movie_progress(pool, anna, home::id(3), 61.25, 5_400.0, 9, 0).await?;
    let old = home::id(1);
    home::episode_progress(pool, anna, 2, 1, 0.1, 1_500.0, 8, true, old)
        .await?;
    sqlx::query(
        "INSERT INTO collection_definitions \
             (id, stable_key, title, owner_type, owner_user_id, visibility) \
         VALUES ($1, $2, 'Rainy days', 'user', $3, 'private')",
    )
    .bind(collection)
    .bind(collection.to_string())
    .bind(anna)
    .execute(pool)
    .await?;
    sqlx::query(
        "INSERT INTO channels(id, owner_id, document) VALUES ($1, $2, $3)",
    )
    .bind(channel)
    .bind(anna)
    .bind(json!({ "name": "Evenings" }))
    .execute(pool)
    .await?;
    let jpeg: Vec<u8> = (0..=255).cycle().take(70_000).collect();
    sqlx::query(
        "INSERT INTO artwork_uploads \
             (id, owner_id, iid, input_hash, token, jpeg, width, height, collection_id) \
         VALUES ($1, $2, $3, 'hash', 'token', $4, 10, 15, $5)",
    )
    .bind(Uuid::now_v7())
    .bind(anna)
    .bind(Uuid::now_v7())
    .bind(jpeg)
    .bind(collection)
    .execute(pool)
    .await?;
    Ok(())
}

// The old-version upgrade case still needs fill() on its own.
async fn fill_with_catalog(pool: &PgPool) -> Result<()> {
    fill(pool).await?;
    sqlx::raw_sql(include_str!("fixtures/catalog_backup.sql"))
        .execute(pool)
        .await?;
    Ok(())
}

/// A fingerprint of every table and the state of every counter.
async fn everything(pool: &PgPool) -> Result<BTreeMap<String, String>> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT format('%I.%I', schemaname, tablename) FROM pg_tables \
         WHERE schemaname IN ('public', 'ferrex') \
           AND tablename <> '_sqlx_migrations'",
    )
    .fetch_all(pool)
    .await?;
    let mut all = BTreeMap::new();
    for table in tables {
        let rows: String = sqlx::query_scalar(&format!(
            "SELECT count(*) || ' ' || coalesce(md5(string_agg(t::text, '|' \
             ORDER BY t::text)), '') FROM {table} t"
        ))
        .fetch_one(pool)
        .await?;
        all.insert(table, rows);
    }
    let counters: Vec<(String, Option<i64>)> = sqlx::query_as(
        "SELECT format('%I.%I', schemaname, sequencename), last_value \
         FROM pg_sequences WHERE schemaname IN ('public', 'ferrex')",
    )
    .fetch_all(pool)
    .await?;
    all.extend(
        counters
            .into_iter()
            .map(|(name, at)| (name, format!("{at:?}"))),
    );
    // Everything that keeps rows in order has to be back as well.
    let rules: Vec<(String, String)> = sqlx::query_as(
        "SELECT 'rule ' || conrelid::regclass || '.' || conname, \
                pg_get_constraintdef(oid) \
         FROM pg_constraint WHERE conrelid <> 0 \
           AND connamespace IN ('public'::regnamespace, 'ferrex'::regnamespace) \
         UNION ALL \
         SELECT 'trigger ' || c.oid::regclass || '.' || tgname, tgenabled::text \
         FROM pg_trigger JOIN pg_class c ON c.oid = tgrelid \
         WHERE NOT tgisinternal \
           AND relnamespace IN ('public'::regnamespace, 'ferrex'::regnamespace)",
    )
    .fetch_all(pool)
    .await?;
    all.extend(rules);
    Ok(all)
}

fn differences(
    a: &BTreeMap<String, String>,
    b: &BTreeMap<String, String>,
) -> Vec<String> {
    let keys = a.keys().chain(b.keys());
    let mut differ: Vec<_> = keys
        .filter(|key| a.get(*key) != b.get(*key))
        .map(|key| format!("{key}: {:?} is {:?}", a.get(key), b.get(key)))
        .collect();
    differ.dedup();
    differ
}

/// A server that was given no secrets.
const NOTHING: AuthConfig = AuthConfig {
    password_pepper: None,
    token_key: None,
    setup_token: None,
};

/// One that was started with `AUTH_PASSWORD_PEPPER`.
fn given(pepper: &str) -> AuthConfig {
    AuthConfig {
        password_pepper: Some(pepper.into()),
        ..NOTHING
    }
}

async fn before_start(pool: &PgPool, store: &Store) -> Result<News> {
    backup::before_start(pool, store, &NOTHING).await
}

/// Somebody at the server itself.
fn operator() -> store::Author {
    store::Author {
        id: None,
        name: "The command line".into(),
    }
}

fn home_with(settings: &str) -> Result<(TempDir, Store)> {
    let home = tempfile::tempdir()?;
    fs::write(home.path().join("ferrex.toml"), settings)?;
    let store = Store::open(home.path().into());
    Ok((home, store))
}

fn backups(store: &Store) -> Vec<Backup> {
    Backups::default().view(store).list
}

/// The disk with the database is gone, and there is a new one. To drop every
/// table at once would take more locks than the tests have together.
async fn lose(pool: &PgPool) -> Result<()> {
    sqlx::raw_sql(
        "DO $$ DECLARE one text; BEGIN \
             FOR one IN SELECT extname FROM pg_extension \
                        WHERE extname <> 'plpgsql' \
             LOOP EXECUTE format('DROP EXTENSION %I CASCADE', one); END LOOP; \
         END $$; \
         ALTER SCHEMA ferrex RENAME TO lost; \
         ALTER SCHEMA public RENAME TO lost_as_well; \
         CREATE SCHEMA public;",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The most locks that this database has at the same time while work is done.
async fn most_locks<T>(
    pool: &PgPool,
    work: impl Future<Output = T>,
) -> (T, i64) {
    let mut most = 0;
    let watch = async {
        loop {
            let now = sqlx::query_scalar(
                "SELECT count(*) FROM pg_locks WHERE database = \
                 (SELECT oid FROM pg_database WHERE datname = current_database())",
            );
            most = now.fetch_one(pool).await.map_or(most, |now| most.max(now));
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    let done = tokio::select! {
        done = work => done,
        () = watch => unreachable!("it never ends"),
    };
    (done, most)
}

const EVERY_5: &str = "[scanning.watch]\nevery = \"5m\"\n";
const EVERY_4: &str = "[scanning.watch]\nevery = \"4m\"\n";

fn settings(home: &Path) -> String {
    fs::read_to_string(home.join("ferrex.toml")).unwrap_or_default()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_lost_database_comes_back_by_itself(pool: PgPool) -> Result<()> {
    fill_with_catalog(&pool).await?;
    let before = everything(&pool).await?;
    let (home, store) = home_with(EVERY_5)?;
    fs::write(home.path().join("accounts.toml"), "anna = 1\n")?;
    Backups::default()
        .make(pool.clone(), &store, &NOTHING, Why::Schedule)
        .await?;
    let made = backups(&store);
    let [backup] = made.as_slice() else {
        panic!("{made:?}")
    };
    assert_eq!((backup.why, &backup.problem), (Why::Schedule, &None));
    let holds = backup.holds;
    assert_eq!((holds.people, holds.films, holds.watched), (1, 41, 2));
    assert_eq!((holds.collections, holds.channels), (1, 1));

    // The settings survived and are newer. The accounts did not.
    fs::write(home.path().join("ferrex.toml"), EVERY_4)?;
    fs::remove_file(home.path().join("accounts.toml"))?;
    // Whoever removes everything by hand meant it.
    sqlx::raw_sql("TRUNCATE libraries CASCADE; DELETE FROM users")
        .execute(&pool)
        .await?;
    before_start(&pool, &store).await?;
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&pool)
        .await?;
    assert_eq!(users, 0);

    lose(&pool).await?;
    before_start(&pool, &store).await?;
    let newer: bool = sqlx::query_scalar(
        "DELETE FROM ferrex.kept_outside RETURNING files_newer",
    )
    .fetch_one(&pool)
    .await?;
    assert!(newer, "whoever joined since the backup is in the files");
    let after = everything(&pool).await?;
    assert_eq!(differences(&before, &after), Vec::<String>::new());
    assert_eq!(settings(home.path()), EVERY_4);
    assert!(home.path().join("accounts.toml").exists());
    let restored = Backups::default().view(&store).restored.unwrap();
    assert_eq!(
        (restored.name, restored.failed),
        (backup.name.clone(), None)
    );

    // A server that has something to lose keeps what it has.
    sqlx::query("UPDATE users SET display_name = 'Anna'")
        .execute(&pool)
        .await?;
    let changed = everything(&pool).await?;
    before_start(&pool, &store).await?;
    assert_eq!(differences(&changed, &everything(&pool).await?).len(), 0);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_lost_history_waits_for_the_disk_with_its_backups(
    pool: PgPool,
) -> Result<()> {
    fill(&pool).await?;
    let before = everything(&pool).await?;
    let (home, store) = home_with("[backup]\nkeep = 1\n")?;
    let places = Places::of(&store);
    let (folder, away) = (&places.folder, home.path().join("away"));
    let make = async || {
        let all = Backups::default();
        all.make(pool.clone(), &store, &NOTHING, Why::Schedule)
            .await
    };
    let told = || missed::look(&places, true);
    let left = || {
        let all = backups(&store).into_iter();
        all.map(|one| one.name).collect::<BTreeSet<_>>()
    };

    // Two of them are from long ago.
    let made = folder.join(make().await?.name);
    let old = ["20260101", "20260102"];
    let old = old.map(|day| format!("ferrex-{day}-040000-schedule.tar"));
    fs::copy(&made, folder.join(&old[0]))?;
    fs::rename(&made, folder.join(&old[1]))?;
    missed::remember(&places);
    assert_eq!(told(), None);

    // The disk is gone, and the database as well.
    fs::rename(folder, &away)?;
    lose(&pool).await?;
    let start = async |why: &str| {
        before_start(&pool, &store).await?;
        let told = told().unwrap();
        assert_eq!(told.weight, Weight::Trouble);
        assert!(told.detail.contains(why), "{told:?}");
        assert!(told.detail.contains("Connect the disk"), "{told:?}");
        anyhow::Ok(())
    };
    start("backups was missing").await?;
    fs::write(folder, "")?;
    start("backups could not be read: ").await?;
    fs::remove_file(folder)?;
    fs::create_dir(folder)?;
    start("there was no backup in ").await?;

    // The server goes on with a new history.
    MIGRATOR.run(&pool).await?;
    make().await?;
    start("there was no backup in ").await?;
    fs::remove_dir_all(folder)?;
    fs::rename(&away, folder)?;
    let new = make().await?.name;
    let all: BTreeSet<_> = old.iter().cloned().chain([new]).collect();
    assert_eq!(left(), all, "the old ones can still bring it back");
    let help = told().unwrap().detail;
    assert!(help.contains("There is a backup from "), "{help}");

    restore_next(&store, &NOTHING, &old[1], operator())?;
    before_start(&pool, &store).await?;
    let after = everything(&pool).await?;
    assert_eq!(differences(&before, &after), Vec::<String>::new());
    assert_eq!(told(), None);
    make().await?;
    assert_eq!(left().len(), 1, "nothing waits for the old ones now");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_restore_brings_back_that_day_and_can_be_undone(
    pool: PgPool,
) -> Result<()> {
    fill(&pool).await?;
    // A viewer's exact gaps, portable instructions and edit clock belong
    // to the snapshot. A temporary replay has no database representation.
    let affected=sqlx::query(
        "WITH enrolled AS (
             INSERT INTO story_viewers(account_id)
             SELECT id FROM users WHERE username='anna' RETURNING *
         ), covered AS (
             INSERT INTO story_coverage(account_id,generation,file_id,revision,played)
             SELECT e.account_id,e.generation,f.id,repeat('c',64),
                    '{[500,6000),[6001,17000)}'::int8multirange
             FROM enrolled e CROSS JOIN media_files f ORDER BY f.id LIMIT 1
             RETURNING *
         ) INSERT INTO story_edits(account_id,generation,name,document,file_ids,
                                   revisions,duration_ms,position_ms,revision,has_links)
           SELECT account_id,generation,'The crossing',$1,ARRAY[file_id],
                  ARRAY[revision],5500,2750,2,false FROM covered")
        .bind(json!({
            "version":1,
            "editions":[{"work":{"kind":"unknown"},"duration_ms":19000,"sha256":"a".repeat(64)}],
            "instructions":{"scenes":[{"source":0,"start_ms":500,"end_ms":6000}],"order":[0]}
        }))
        .execute(&pool).await?;
    assert_eq!(affected.rows_affected(), 1);
    let that_day = everything(&pool).await?;
    let (home, store) = home_with(EVERY_5)?;
    let connections = Connections::open(home.path());
    let key = |name: &str| {
        let by = store::Author {
            id: None,
            name: "Anna".into(),
        };
        let wanted = WantedKey {
            name: name.into(),
            may: May::Look,
        };
        connections.make_key(&wanted, by)
    };
    let (revoked, _) = (key("Homepage")?, key("Script")?);
    Backups::default()
        .make(pool.clone(), &store, &NOTHING, Why::Asked)
        .await?;
    let name = backups(&store).remove(0).name;
    connections.revoke_key(&revoked.id)?;
    let works = || {
        let now = Connections::open(home.path());
        now.find_key(&revoked.key).is_some()
    };
    assert!(!works());

    sqlx::query("DELETE FROM story_viewers")
        .execute(&pool)
        .await?;
    sqlx::query("DELETE FROM collection_definitions")
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE user_watch_progress SET position = 1")
        .execute(&pool)
        .await?;
    fs::write(home.path().join("ferrex.toml"), EVERY_4)?;
    let today = everything(&pool).await?;

    let next = home.path().join("restore-next.json");
    let ask = |name: &str| {
        let wanted = json!({ "name": name, "by": { "name": "Anna" } });
        fs::write(&next, wanted.to_string())
    };
    ask(&name)?;
    let (done, locks) = most_locks(&pool, before_start(&pool, &store)).await;
    let news = done?;
    // An ordinary PostgreSQL has room for 6400, and others need some as well.
    assert!(locks < 4_000, "{locks}");
    assert_eq!(differences(&that_day, &everything(&pool).await?).len(), 0);
    assert_eq!(settings(home.path()), EVERY_5);
    assert!(!next.exists(), "it happens once");
    // Whoever revoked a key since has to hear that it is back.
    let [_, (_, keys)] = news.as_slice() else {
        panic!("{news:?}")
    };
    let said = format!("{keys:?}");
    assert!(works() && said.contains("Homepage"), "{said}");
    assert!(!said.contains("Script"), "it was there all the time");

    let undo = backups(&store);
    let undo = undo.iter().find(|one| one.why == Why::Restore).unwrap();
    ask(&undo.name)?;
    let news = before_start(&pool, &store).await?;
    assert_eq!(differences(&today, &everything(&pool).await?).len(), 0);
    assert_eq!(settings(home.path()), EVERY_4);
    assert_eq!((news.len(), works()), (1, false), "{news:?}");

    // Half a file changes nothing, and says so.
    let file = home.path().join("backups").join(&name);
    let whole = fs::read(&file)?;
    fs::write(&file, &whole[..whole.len() / 2])?;
    ask(&name)?;
    before_start(&pool, &store).await?;
    assert_eq!(differences(&today, &everything(&pool).await?).len(), 0);
    let restored = Backups::default().view(&store).restored.unwrap();
    let why = restored.failed.unwrap();
    assert!(why.contains("damaged"), "{why}");
    Ok(())
}

/// The only backup of a server, as somebody takes it to another one.
fn take_along(from: &Store, to: &Store) -> Result<String> {
    let name = backups(from).remove(0).name;
    let folder = to.home().join("backups");
    fs::create_dir_all(&folder)?;
    fs::copy(from.home().join("backups").join(&name), folder.join(&name))?;
    Ok(name)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_restore_locks_nobody_out(pool: PgPool) -> Result<()> {
    fill(&pool).await?;
    let (_old_home, old) = home_with(EVERY_5)?;
    let pepper = given("what the old server was given");
    Backups::default()
        .make(pool.clone(), &old, &pepper, Why::Asked)
        .await?;

    // This one made up its own.
    let (home, new) = home_with(EVERY_4)?;
    let keys = "password_pepper = \"what this one made up\"\n";
    fs::write(home.path().join("keys.toml"), keys)?;
    let name = take_along(&old, &new)?;
    let refused = restore_next(&new, &NOTHING, &name, operator());
    let refused = refused.unwrap_err();
    let needs = |why: &str| why.contains("AUTH_PASSWORD_PEPPER");
    assert!(needs(&refused.to_string()), "{refused}");

    // A command without the server's variables cannot tell. The server can.
    let (_shell, unknown) = home_with(EVERY_4)?;
    take_along(&old, &unknown)?;
    restore_next(&unknown, &NOTHING, &name, operator())?;
    let next = "restore-next.json";
    fs::rename(unknown.home().join(next), home.path().join(next))?;
    before_start(&pool, &new).await?;
    let restored = || Backups::default().view(&new).restored.unwrap();
    let why = restored().failed.unwrap();
    assert!(needs(&why), "{why}");
    assert_eq!(settings(home.path()), EVERY_4);
    assert_eq!(backups(&new).len(), 1, "nothing was about to change");

    restore_next(&new, &pepper, &name, operator())?;
    backup::before_start(&pool, &new, &pepper).await?;
    assert_eq!(restored().failed, None);
    assert_eq!(settings(home.path()), EVERY_5);

    // A lost database waits for the right one as well.
    lose(&pool).await?;
    let other = given("something else");
    let stopped = backup::before_start(&pool, &new, &other).await;
    let stopped = stopped.unwrap_err();
    assert!(needs(&stopped.to_string()), "{stopped}");
    backup::before_start(&pool, &new, &pepper).await?;
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&pool)
        .await?;
    assert_eq!(users, 1);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn passwords_bring_their_key_along(pool: PgPool) -> Result<()> {
    fill(&pool).await?;
    let (old_home, old) = home_with(EVERY_5)?;
    let theirs = "password_pepper = \"what the old server made up\"\n";
    fs::write(old_home.path().join("keys.toml"), theirs)?;
    Backups::default()
        .make(pool.clone(), &old, &NOTHING, Why::Asked)
        .await?;

    // It was started once before the backup was there.
    let (home, new) = home_with(EVERY_4)?;
    let ours = "password_pepper = \"what the first start made up\"\n";
    fs::write(home.path().join("keys.toml"), ours)?;
    take_along(&old, &new)?;
    lose(&pool).await?;

    let chosen = given("a chosen one");
    let stopped = backup::before_start(&pool, &new, &chosen).await;
    let stopped = stopped.unwrap_err().to_string();
    assert!(stopped.contains("home/keys.toml"), "{stopped}");

    before_start(&pool, &new).await?;
    let read = |name: &str| fs::read_to_string(home.path().join(name));
    assert_eq!(read("keys.toml")?, theirs);
    assert_eq!(read("keys.toml.old")?, ours);
    assert_eq!(settings(home.path()), EVERY_4, "the other files are newer");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_backup_that_failed_is_missing_until_another_one_works(
    pool: PgPool,
) -> Result<()> {
    fill(&pool).await?;
    let (home, store) = home_with(EVERY_5)?;
    let open = || Backups::open(home.path());
    let make = async |all: &Backups| {
        all.make(pool.clone(), &store, &NOTHING, Why::Asked).await
    };
    let first = make(&open()).await?;

    // The disk with the backups is gone for a while.
    let (folder, away) =
        (home.path().join("backups"), home.path().join("away"));
    fs::rename(&folder, &away)?;
    fs::write(&folder, "")?;
    let all = open();
    assert!(make(&all).await.is_err());
    let failed = all.failed();
    assert!(failed.is_some());
    assert_eq!(open().failed(), failed, "a new start changes nothing");
    fs::remove_file(&folder)?;
    fs::rename(&away, &folder)?;
    assert_eq!(open().failed(), failed, "nobody has made one yet");

    // The server makes one itself before it restores another.
    let restore = async |name: &str| {
        let wanted = json!({ "name": name, "by": { "name": "Anna" } });
        fs::write(home.path().join("restore-next.json"), wanted.to_string())?;
        before_start(&pool, &store).await
    };
    restore(&first.name).await?;
    assert_eq!(open().failed(), None);
    let made = backups(&store);
    let undo = made.iter().find(|one| one.why == Why::Restore).unwrap();
    restore(&undo.name).await?;
    assert_eq!(open().failed(), None, "it is no part of a backup");

    assert!(make(&all).await.is_ok());
    assert_eq!(all.failed(), None);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn what_another_server_left_is_set_aside(pool: PgPool) -> Result<()> {
    fill(&pool).await?;
    let pepper = given("the same for both");
    let of = |server: u128| {
        json!({ "server_id": Uuid::from_u128(server) }).to_string()
    };
    let (old_home, old) = home_with(EVERY_5)?;
    fs::write(old_home.path().join("server.json"), of(1))?;
    Backups::default()
        .make(pool.clone(), &old, &pepper, Why::Asked)
        .await?;

    // The first one is the same server, which began with both since then.
    for (server, goes) in [(1, false), (2, true)] {
        let (home, new) = home_with(EVERY_4)?;
        let place = |name: &str| home.path().join(name);
        for name in ["server.json", "matches.json", "remote.json"] {
            fs::write(place(name), of(server))?;
        }
        let name = take_along(&old, &new)?;
        restore_next(&new, &pepper, &name, operator())?;
        backup::before_start(&pool, &new, &pepper).await?;
        assert_eq!(fs::read_to_string(place("server.json"))?, of(1));
        for name in ["matches.json", "remote.json"] {
            let aside = place(&format!("{name}.old"));
            assert_eq!((place(name).exists(), aside.exists()), (!goes, goes));
        }
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_backup_has_the_key_for_remote_access_wherever_it_lies(
    pool: PgPool,
) -> Result<()> {
    let home = tempfile::tempdir()?;
    let place = |name: &str| home.path().join(name);
    let of = |server: u128, key: &str| {
        let server = Uuid::from_u128(server);
        json!({ "server_id": server, "key": key }).to_string()
    };
    fs::write(place("server.json"), of(1, ""))?;
    let chosen = place("direct/identity.json");
    let settings = format!("[remote]\nidentity = {chosen:?}\n");
    fs::write(place("ferrex.toml"), settings)?;
    let store = Store::open(home.path().into());
    let backed_up = async || {
        let made = Backups::default()
            .make(pool.clone(), &store, &NOTHING, Why::Asked)
            .await?;
        let file = place("backups").join(made.name);
        let key = archive::home_file(&file, "remote.json")?;
        anyhow::Ok(key.map(String::from_utf8).transpose()?)
    };
    assert_eq!(backed_up().await?, None, "nobody has turned it on");
    let before = of(1, "from before somebody chose the place");
    fs::write(place("remote.json"), &before)?;
    assert_eq!(backed_up().await?.as_ref(), Some(&before));

    // Whatever is in the chosen place, there is a backup.
    fs::create_dir_all(&chosen)?;
    assert_eq!(backed_up().await?.as_ref(), Some(&before));
    fs::remove_dir(&chosen)?;
    let too_large = of(1, &"key".repeat(9_999));
    for of_no_use in [of(2, "key"), too_large, "half a ke".into()] {
        fs::write(&chosen, of_no_use)?;
        assert_eq!(backed_up().await?.as_ref(), Some(&before));
    }
    let used = of(1, "the one that devices know");
    fs::write(&chosen, &used)?;
    assert_eq!(backed_up().await?.as_ref(), Some(&used));

    // A restore puts it where a server looks for it that has none.
    let name = backups(&store).remove(0).name;
    restore_next(&store, &NOTHING, &name, operator())?;
    before_start(&pool, &store).await?;
    let restored = Backups::default().view(&store).restored.unwrap();
    assert_eq!(restored.failed, None);
    assert_eq!(fs::read_to_string(place("remote.json"))?, used);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_file_that_finds_no_place_stops_the_restore(
    pool: PgPool,
) -> Result<()> {
    fill(&pool).await?;
    let (home, store) = home_with(EVERY_5)?;
    let accounts = home.path().join("accounts.toml");
    fs::write(&accounts, "anna = 1\n")?;
    Backups::default()
        .make(pool.clone(), &store, &NOTHING, Why::Asked)
        .await?;
    let name = backups(&store).remove(0).name;

    sqlx::query("DELETE FROM collection_definitions")
        .execute(&pool)
        .await?;
    let today = everything(&pool).await?;
    fs::write(home.path().join("ferrex.toml"), EVERY_4)?;
    // Docker makes a folder of a file that it should map and cannot find.
    fs::remove_file(&accounts)?;
    fs::create_dir(&accounts)?;
    restore_next(&store, &NOTHING, &name, operator())?;
    before_start(&pool, &store).await?;

    let restored = Backups::default().view(&store).restored.unwrap();
    let why = restored.failed.unwrap();
    assert!(why.contains("accounts.toml"), "{why}");
    let after = everything(&pool).await?;
    assert_eq!(differences(&today, &after), Vec::<String>::new());
    assert_eq!(settings(home.path()), EVERY_4);
    assert!(!home.path().join(".restored").exists());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_interrupted_restore_counts_as_a_whole_or_not_at_all(
    pool: PgPool,
) -> Result<()> {
    fill_with_catalog(&pool).await?;
    let before = everything(&pool).await?;
    let (home, store) = home_with(EVERY_5)?;
    let cut_off = [
        // When only the first migration of the new schema had run.
        (
            "ALTER SCHEMA ferrex RENAME TO ferrex_replaced; \
             CREATE SCHEMA ferrex; CREATE TABLE ferrex.restoring (); \
             ALTER FUNCTION public.uuid_generate_v7() SET SCHEMA ferrex",
            false,
        ),
        // While the backup came in.
        (
            "ALTER SCHEMA ferrex RENAME TO ferrex_replaced; \
             CREATE SCHEMA ferrex; CREATE TABLE ferrex.restoring (); \
             CREATE TABLE ferrex.users (id uuid PRIMARY KEY); \
             CREATE TABLE ferrex.films (id uuid REFERENCES ferrex.users)",
            false,
        ),
        // When it was complete, and the old rows were being dropped.
        (
            "CREATE SCHEMA ferrex_replaced; \
             CREATE TABLE ferrex_replaced.users (id uuid PRIMARY KEY); \
             CREATE TABLE ferrex_replaced.films (LIKE ferrex_replaced.users)",
            true,
        ),
        // When only files were left to do.
        ("SELECT 1", true),
    ];
    for (state, counts) in cut_off {
        sqlx::raw_sql(state).execute(&pool).await?;
        fs::write(home.path().join("ferrex.toml"), EVERY_5)?;
        let waiting = home.path().join(".restored");
        fs::create_dir(&waiting)?;
        fs::write(waiting.join("ferrex.toml"), EVERY_4)?;
        before_start(&pool, &store).await?;
        let expected = if counts { EVERY_4 } else { EVERY_5 };
        assert_eq!(settings(home.path()), expected, "{state}");
        assert!(!waiting.exists());
        let after = everything(&pool).await?;
        assert_eq!(differences(&before, &after), Vec::<String>::new());
        let left: bool = sqlx::query_scalar(
            "SELECT to_regnamespace('ferrex_replaced') IS NOT NULL",
        )
        .fetch_one(&pool)
        .await?;
        assert!(!left);
        // Every new row needs one.
        sqlx::query("SELECT uuidv7()").execute(&pool).await?;
    }
    Ok(())
}

/// Stops everything else that uses this database, as its own end would. All
/// of it on one connection: for each one that was stopped the pool makes a new
/// one, and there would always be another to stop.
async fn cut_off_others(pool: &PgPool) -> Result<()> {
    let ended = "SELECT count(pg_terminate_backend(pid)) \
                 FROM pg_stat_activity \
                 WHERE datname = current_database() \
                   AND backend_type = 'client backend' \
                   AND pid <> pg_backend_pid()";
    let mut own = pool.acquire().await?;
    loop {
        let left: i64 = sqlx::query_scalar(ended).fetch_one(&mut *own).await?;
        if left == 0 {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_restore_that_was_cut_off_begins_anew(pool: PgPool) -> Result<()> {
    fill_with_catalog(&pool).await?;
    let that_day = everything(&pool).await?;
    let (home, store) = home_with(EVERY_5)?;
    Backups::default()
        .make(pool.clone(), &store, &NOTHING, Why::Asked)
        .await?;
    let name = backups(&store).remove(0).name;
    sqlx::query("DELETE FROM collection_definitions")
        .execute(&pool)
        .await?;

    restore_next(&store, &NOTHING, &name, operator())?;
    let begun = async {
        let begun = "SELECT to_regclass('ferrex.restoring') IS NOT NULL";
        let mut looks = tokio::time::interval(Duration::from_millis(2));
        while !sqlx::query_scalar::<_, bool>(begun)
            .fetch_one(&pool)
            .await?
        {
            looks.tick().await;
        }
        anyhow::Ok(())
    };
    tokio::select! {
        done = before_start(&pool, &store) => panic!("too soon: {done:?}"),
        begun = begun => begun?,
    }
    cut_off_others(&pool).await?;
    before_start(&pool, &store).await?;
    let restored = || Backups::default().view(&store).restored.unwrap();
    assert_eq!(restored().failed, None);
    let after = everything(&pool).await?;
    assert_eq!(differences(&that_day, &after), Vec::<String>::new());
    let next = home.path().join("restore-next.json");
    assert!(!next.exists(), "it happens once");

    // A server that dies of it starts normally in the end.
    let by = json!({ "name": "Anna" });
    let wanted = json!({ "name": name, "by": by, "tries": 3 });
    fs::write(&next, wanted.to_string())?;
    before_start(&pool, &store).await?;
    let why = restored().failed.unwrap();
    assert!(why.contains("3 times") && !next.exists(), "{why}");
    Ok(())
}

/// The migrations up to one of them, as an earlier version had them.
fn up_to(version: i64) -> Migrator {
    let some = MIGRATOR.iter().filter(|one| one.version <= version);
    Migrator {
        migrations: Cow::Owned(some.cloned().collect()),
        ..Migrator::DEFAULT
    }
}

/// A database that an earlier version made.
async fn as_of(version: i64, pool: &PgPool) -> Result<PgPool> {
    let mut one = pool.acquire().await?;
    // First of all, so that the ledger of the updates is where it belongs.
    for prepare in ["CREATE SCHEMA ferrex", "SET search_path = ferrex, public"]
    {
        sqlx::query(prepare).execute(&mut *one).await?;
    }
    up_to(version).run(&mut *one).await?;
    let options = pool.connect_options().as_ref().clone();
    let options = options.options([("search_path", "ferrex,public")]);
    Ok(PgPool::connect_with(options).await?)
}

#[sqlx::test(migrations = false)]
async fn an_older_backup_goes_through_the_updates_since(
    pool: PgPool,
) -> Result<()> {
    let pool = as_of(83, &pool).await?;
    fill(&pool).await?;

    // The update makes a backup first, but does not fail without one.
    let (home, store) = home_with(EVERY_5)?;
    let failed = || Backups::open(home.path()).failed();
    let folder = home.path().join("backups");
    fs::write(&folder, "in the place of the folder")?;
    before_start(&pool, &store).await?;
    let told = failed().unwrap().told();
    assert!(told.contains("backups cannot be written to: "), "{told}");
    fs::remove_file(&folder)?;
    before_start(&pool, &store).await?;
    assert_eq!(failed(), None);
    let made = backups(&store);
    let [backup] = made.as_slice() else {
        panic!("{made:?}")
    };
    assert_eq!((backup.why, &backup.problem), (Why::Update, &None));
    MIGRATOR.run(&pool).await?;
    let updated = everything(&pool).await?;

    lose(&pool).await?;
    before_start(&pool, &store).await?;
    MIGRATOR.run(&pool).await?;
    let again = everything(&pool).await?;
    assert_eq!(differences(&updated, &again), Vec::<String>::new());
    Ok(())
}

#[sqlx::test(migrations = false)]
async fn a_restore_takes_nothing_out_of_the_record_of_changes(
    pool: PgPool,
) -> Result<()> {
    // One backup is older than the record itself, and one has the first half.
    let pool = as_of(83, &pool).await?;
    fill(&pool).await?;
    let (home, store) = home_with(EVERY_5)?;
    before_start(&pool, &store).await?;
    MIGRATOR.run(&pool).await?;
    let did = |what: &str| Change::new("test.done", Target::server(), what);
    Author::default().record(&pool, did("Before")).await?;
    Backups::default()
        .make(pool.clone(), &store, &NOTHING, Why::Asked)
        .await?;
    let ben = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO users(id, username, display_name) VALUES ($1, 'ben', 'Ben')",
    )
    .bind(ben)
    .execute(&pool)
    .await?;
    let by_ben = Author::default().with_account(Some(ben));
    by_ben.record(&pool, did("Afterwards")).await?;

    // The last one was made between a restore and the update that followed.
    for why in [Why::Asked, Why::Update, Why::Update] {
        let made = backups(&store);
        let name = &made.iter().find(|one| one.why == why).unwrap().name;
        let wanted = json!({ "name": name, "by": { "name": "Anna" } });
        let next = home.path().join("restore-next.json");
        fs::write(next, wanted.to_string())?;
        let news = before_start(&pool, &store).await?;
        let [(anna, _)] = news.as_slice() else {
            panic!("Anna has no account to record it with: {news:?}")
        };
        assert_eq!(anna.name.as_deref(), Some("Anna"));
        let restored = Backups::default().view(&store).restored.unwrap();
        assert_eq!((&restored.name, restored.failed), (name, None));
        // As the server does right after that.
        MIGRATOR.run(&pool).await?;

        type Row = (String, Option<String>, Option<Uuid>);
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT summary, actor_name, actor_id FROM server_changes \
             ORDER BY changed_at",
        )
        .fetch_all(&pool)
        .await?;
        let afterwards = ("Afterwards".into(), Some("ben".into()), None);
        assert_eq!(rows, [("Before".into(), None, None), afterwards]);
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn starting_from_nothing_leaves_a_new_database_with_its_settings(
    pool: PgPool,
) -> Result<()> {
    let mut new = everything(&pool).await?;
    fill_with_catalog(&pool).await?;
    sqlx::raw_sql(
        "INSERT INTO settings_moved DEFAULT VALUES;
         INSERT INTO conversion_limits (limits, updated_by)
         SELECT '{\"convert\": false}', id FROM users;
         INSERT INTO auth_security_settings
             (admin_password_policy, user_password_policy, pin_policy,
              device_trust_policy, updated_by)
         SELECT '{}', '{}', '{}', '{}', id FROM users;
         UPDATE semantic_discovery_budget SET monthly_token_budget = 5;
         UPDATE discovery_model_settings SET model = 'a', provider = 'b';
         CREATE FUNCTION public.refuse() RETURNS trigger LANGUAGE plpgsql
         AS $$ BEGIN RAISE 'not this one'; END $$;
         CREATE TRIGGER refuse BEFORE DELETE ON users
         FOR EACH ROW EXECUTE FUNCTION public.refuse();",
    )
    .execute(&pool)
    .await?;
    let server = "SELECT server_id, corpus_revision FROM content_access_server";
    let before: (Uuid, i64) = sqlx::query_as(server).fetch_one(&pool).await?;

    let backup = Made {
        name: "before.tar".into(),
        holds: Holds::default(),
    };
    let author = Author::default();
    let empty = || nothing::empty(&pool, &author, &backup);

    // Accounts go last. If one of them stays, so does everything.
    let full = everything(&pool).await?;
    let refused = empty().await.unwrap_err();
    assert!(
        format!("{refused:#}").contains("not this one"),
        "{refused:#}"
    );
    let still = everything(&pool).await?;
    assert_eq!(differences(&full, &still), Vec::<String>::new());

    sqlx::raw_sql("DROP FUNCTION public.refuse() CASCADE")
        .execute(&pool)
        .await?;
    empty().await?;
    let mut now = everything(&pool).await?;
    // Counters go on, so that no number is given out twice.
    for all in [&mut new, &mut now] {
        all.retain(|_, state| *state != "None" && !state.starts_with("Some("));
    }
    let differ: BTreeSet<_> = differences(&new, &now)
        .iter()
        .filter_map(|one| Some(one.split_once(':')?.0.to_owned()))
        .collect();
    let stays = [
        "ferrex.auth_security_settings",
        "ferrex.catalog_index_state",
        "ferrex.content_access_server",
        "ferrex.conversion_limits",
        "ferrex.discovery_model_settings",
        "ferrex.kept_outside",
        "ferrex.semantic_discovery_budget",
        "ferrex.server_changes",
        "ferrex.settings_moved",
    ];
    assert_eq!(
        differ,
        stays.map(String::from).into(),
        "name a table in empty.sql whose rows come from a migration"
    );
    let after: (Uuid, i64) = sqlx::query_as(server).fetch_one(&pool).await?;
    assert_eq!(after.0, before.0, "paired devices know the server by it");
    assert!(after.1 > before.1, "apps refuse a revision that goes back");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn nothing_in_a_backup_needs_what_is_left_out(
    pool: PgPool,
) -> Result<()> {
    let missing: Vec<String> = sqlx::query_scalar(
        "SELECT conrelid::regclass || '.' || conname FROM pg_constraint \
         WHERE contype = 'f' \
           AND confrelid IN ('ferrex.media_inspections'::regclass, \
                             'ferrex.playbacks'::regclass, \
                             'ferrex.playback_marker_features'::regclass, \
                             'ferrex.playback_marker_storage'::regclass, \
                             'ferrex.playback_marker_imports'::regclass) \
           AND conrelid NOT IN ('ferrex.media_inspections'::regclass, \
                                'ferrex.playbacks'::regclass, \
                                'ferrex.playback_marker_features'::regclass, \
                                'ferrex.playback_marker_storage'::regclass, \
                                'ferrex.playback_marker_imports'::regclass)",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(missing, Vec::<String>::new());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn broadcast_archive_restores_the_edition_and_its_private_trash_state(
    pool: PgPool,
) -> Result<()> {
    let (home, store) = home_with(EVERY_5)?;
    let disk = tempfile::tempdir()?;
    let [owner, other, origin, item, file] =
        std::array::from_fn(|_| Uuid::new_v4());
    let library = Uuid::new_v5(&origin, b"recorded-films");
    let settings = format!(
        "[storage]\ndirectory='{}'\n[[sources]]\nid='{origin}'\nkind='xtream'\nname='Television'\nusers=['{owner}']\n",
        disk.path().display()
    );
    let config = home.path().join("live-tv.toml");
    fs::write(&config, &settings)?;
    let root = disk.path().join(".ferrex-dvr-v1");
    let media = root.join("media");
    fs::create_dir_all(&media)?;
    let path = media.join(format!("{item}.mkv"));
    fs::write(&path, b"local recording")?;
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES ($1,'one','One'),($2,'two','Two')")
        .bind(owner).bind(other).execute(&pool).await?;
    let roots = json!({"folder":root,"libraries":[{"library":library,"origin":origin,"name":"Recordings",
        "episodic":false,"everyone":false,"audience":[owner]}]});
    assert!(
        sqlx::query_scalar::<_, bool>("SELECT ferrex.broadcast_configure($1)")
            .bind(roots)
            .fetch_one(&pool)
            .await?
    );
    let data = json!({"item":item,"file":file,"home":library,"library":library,"origin":origin,"owner":owner,
        "path":path,"filename":format!("{item}.mkv"),"bytes":15,"duration_ms":45_000,
        "technical":{"broadcast":{"recording":item}},"title":"Morning news","station":"Television","aired":1_800_000_000});
    let published: serde_json::Value =
        sqlx::query_scalar("SELECT ferrex.broadcast_publish($1)")
            .bind(data)
            .fetch_one(&pool)
            .await?;
    assert_eq!(published["item"], json!(item));
    assert!(
        sqlx::query_scalar::<_, bool>(
            "SELECT ferrex.broadcast_trash($1, true)"
        )
        .bind(item)
        .fetch_one(&pool)
        .await?
    );
    let ledger = json!({"history":{(owner.to_string()):{(item.to_string()):1_800_000_000}}});
    sqlx::query(
        "INSERT INTO ferrex.broadcast_state(revision,ledger) VALUES (7,$1)",
    )
    .bind(&ledger)
    .execute(&pool)
    .await?;
    let made = Backups::default()
        .make(pool.clone(), &store, &NOTHING, Why::Schedule)
        .await?;
    let archive = Places::of(&store).folder.join(made.name);
    assert_eq!(
        archive::home_file(&archive, "live-tv.toml")?.as_deref(),
        Some(settings.as_bytes())
    );
    fs::remove_file(&config)?;
    fs::write(&path, b"the disk stayed mounted")?;
    lose(&pool).await?;
    before_start(&pool, &store).await?;
    assert_eq!(fs::read_to_string(config)?, settings);
    assert_eq!(fs::read_to_string(path)?, "the disk stayed mounted");
    let saved: (i64, serde_json::Value) =
        sqlx::query_as("SELECT revision,ledger FROM ferrex.broadcast_state")
            .fetch_one(&pool)
            .await?;
    assert_eq!(saved, (7, ledger));
    let recovered:(Uuid,bool,bool,bool,bool)=sqlx::query_as(
        "SELECT a.file_id,a.trashed,f.is_available,
         ferrex.content_account_can_read_library($2,a.home),ferrex.content_account_can_read_library($3,a.home)
         FROM ferrex.broadcast_assets a JOIN ferrex.media_files f ON a.file_id=f.id WHERE a.recording=$1")
        .bind(item).bind(owner).bind(other).fetch_one(&pool).await?;
    assert_eq!(recovered, (file, true, false, true, false));
    assert!(
        sqlx::query_scalar::<_, bool>(
            "SELECT ferrex.broadcast_trash($1, false)"
        )
        .bind(item)
        .fetch_one(&pool)
        .await?
    );
    Ok(())
}
