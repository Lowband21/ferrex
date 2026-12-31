#![cfg(all(feature = "database", feature = "scan-runtime"))]
//! Ordinary bootstrap/restart and real legacy failure, in owned empty DBs.
//! No sqlx::test auto-migrator may hide the startup path under test.
use ferrex_core::{
    MIGRATOR,
    api::types::ScanRunMode,
    database::{PostgresDatabase, catalog_migrations},
    domain::scan::orchestration::{
        NewScanStartCommand, PostgresScanRunRepository, ScanRunRepository,
    },
    types::LibraryId,
};
use sqlx::{
    Connection, PgConnection, PgPool, migrate::Migrator,
    postgres::PgPoolOptions,
};
use std::borrow::Cow;
use uuid::Uuid;

struct Fixture {
    url: String,
    name: String,
    admin: String,
}
impl Fixture {
    async fn new(label: &str) -> Self {
        let admin = std::env::var("FERREX_BOOTSTRAP_ADMIN_URL")
            .expect("owned bootstrap cluster required");
        assert!(
            url::Url::parse(&admin)
                .unwrap()
                .query_pairs()
                .any(|(key, value)| key == "host"
                    && value.starts_with("/tmp/fxmb.")),
            "only the owned temporary socket is admitted"
        );
        let name = format!("bootstrap_{}_{}", label, Uuid::new_v4().simple());
        let mut connection = PgConnection::connect(&admin).await.unwrap();
        sqlx::query(&format!("CREATE DATABASE {name}"))
            .execute(&mut connection)
            .await
            .unwrap();
        let mut url = url::Url::parse(&admin).unwrap();
        select_database(&mut url, &name);
        Self {
            url: url.to_string(),
            name,
            admin,
        }
    }
    async fn pool(&self) -> PgPool {
        let pool = PgPoolOptions::new()
            .max_connections(3)
            .after_connect(|c, _| {
                Box::pin(async move {
                    sqlx::query("SET search_path = ferrex, public")
                        .execute(c)
                        .await?;
                    Ok(())
                })
            })
            .connect(&self.url)
            .await
            .unwrap();
        self.assert_own_database(&pool).await;
        pool
    }
    async fn database(&self) -> PostgresDatabase {
        let db = PostgresDatabase::new(&self.url, None, Default::default())
            .await
            .unwrap();
        self.assert_own_database(db.pool()).await;
        db
    }
    /// Every test runs destructive DDL right after connecting, so a URL that
    /// selected any database other than the owned one must stop it first.
    /// Names only the databases, never the URL, to keep credentials out.
    async fn assert_own_database(&self, pool: &PgPool) {
        let actual: String =
            sqlx::query_scalar("SELECT current_database()::text")
                .fetch_one(pool)
                .await
                .unwrap();
        assert!(
            actual == self.name,
            "fixture URL selected database {actual:?} instead of its own {:?}",
            self.name
        );
    }
    async fn cleanup(self) {
        let mut c = PgConnection::connect(&self.admin).await.unwrap();
        sqlx::query(&format!("DROP DATABASE {} WITH (FORCE)", self.name))
            .execute(&mut c)
            .await
            .unwrap();
    }
}
/// Points `url` at `database_name`. sqlx applies a `dbname` query parameter
/// after the URL path, and the socket-style URLs that
/// `scripts/dev/sqlx-db.sh` writes carry one, so it must be dropped or the
/// new path is silently ignored. Rewriting the remaining pairs may re-encode
/// their values (e.g. `,` as `%2C`); sqlx decodes them to the same values.
fn select_database(url: &mut url::Url, database_name: &str) {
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
fn predecessor() -> Migrator {
    Migrator {
        migrations: Cow::Owned(
            MIGRATOR
                .iter()
                .filter(|m| m.version < 63)
                .cloned()
                .collect(),
        ),
        ..Migrator::DEFAULT
    }
}
async fn history(pool: &PgPool, schema: &str) -> (i64, serde_json::Value) {
    let oid = sqlx::query_scalar::<_, i64>(
        "SELECT coalesce(to_regclass($1)::oid::bigint,0)",
    )
    .bind(format!("{schema}._sqlx_migrations"))
    .fetch_one(pool)
    .await
    .unwrap();
    if oid == 0 {
        return (0, serde_json::json!([]));
    }
    let rows=sqlx::query_scalar::<_,serde_json::Value>(&format!(
        "SELECT coalesce(jsonb_agg(to_jsonb(t) ORDER BY version),'[]'::jsonb) FROM {schema}._sqlx_migrations t"))
        .fetch_one(pool).await.unwrap();
    (oid, rows)
}
async fn seed(pool: &PgPool) -> (Uuid, LibraryId, Uuid, Uuid) {
    let actor = Uuid::now_v7();
    let lib = LibraryId(Uuid::now_v7());
    let command = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,$2)")
        .bind(actor)
        .bind(format!("bootstrap-{actor}"))
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'retained bootstrap library','movies',ARRAY['/synthetic/bootstrap'])").bind(lib.to_uuid()).execute(pool).await.unwrap();
    let admitted = PostgresScanRunRepository::new(pool.clone())
        .admit_start_command(NewScanStartCommand {
            caller_id: actor,
            library_id: lib,
            command_id: command,
            mode: ScanRunMode::Manual,
        })
        .await
        .unwrap();
    (actor, lib, command, admitted.record.admission().scan_id)
}
async fn application(pool: &PgPool) -> serde_json::Value {
    sqlx::query_scalar("SELECT jsonb_build_object('users',(SELECT jsonb_agg(to_jsonb(t) ORDER BY id) FROM ferrex.users t),'libraries',(SELECT jsonb_agg(to_jsonb(t) ORDER BY id) FROM ferrex.libraries t),'runs',(SELECT jsonb_agg(to_jsonb(t) ORDER BY scan_id) FROM ferrex.library_scan_runs t),'receipts',(SELECT jsonb_agg(to_jsonb(t) ORDER BY command_id) FROM ferrex.scan_start_command_receipts t))")
        .fetch_one(pool).await.unwrap()
}
async fn verify_receipt(pool: &PgPool, ids: (Uuid, LibraryId, Uuid, Uuid)) {
    let row = PostgresScanRunRepository::new(pool.clone())
        .load_start_command(ids.0, ids.1, ids.2)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.admission().scan_id, ids.3);
    assert_eq!(row.receipt.command_id, ids.2);
}

#[tokio::test]
async fn fresh_start_and_two_pool_restarts_keep_one_ledger_and_receipt() {
    let f = Fixture::new("fresh").await;
    let db = f.database().await;
    db.initialize_schema().await.unwrap();
    let ids = seed(db.pool()).await;
    let before = application(db.pool()).await;
    let ledger = history(db.pool(), "ferrex").await;
    assert_eq!(ledger.1.as_array().unwrap().len(), MIGRATOR.iter().count());
    assert_eq!(history(db.pool(), "public").await.0, 0);
    db.pool().close().await;
    drop(db);
    for _ in 0..2 {
        let db = f.database().await;
        db.initialize_schema().await.unwrap();
        assert_eq!(history(db.pool(), "ferrex").await, ledger);
        assert_eq!(application(db.pool()).await, before);
        verify_receipt(db.pool(), ids).await;
        assert_eq!(history(db.pool(), "public").await.0, 0);
        db.pool().close().await;
    }
    f.cleanup().await;
}

#[tokio::test]
async fn canonical_predecessor_upgrades_without_rewriting_existing_rows() {
    let f = Fixture::new("upgrade").await;
    let pool = f.pool().await;
    sqlx::query("CREATE SCHEMA ferrex")
        .execute(&pool)
        .await
        .unwrap();
    predecessor().run(&pool).await.unwrap();
    let before = history(&pool, "ferrex").await;
    pool.close().await;
    let db = f.database().await;
    db.initialize_schema().await.unwrap();
    let after = history(db.pool(), "ferrex").await;
    assert_eq!(after.0, before.0);
    assert_eq!(
        &after.1.as_array().unwrap()[..before.1.as_array().unwrap().len()],
        before.1.as_array().unwrap()
    );
    assert_eq!(
        after.1.as_array().unwrap().last().unwrap()["version"],
        MIGRATOR.iter().last().unwrap().version
    );
    db.pool().close().await;
    f.cleanup().await;
}

async fn recover_legacy(with_shadow: bool) {
    let f = Fixture::new(if with_shadow { "split" } else { "public" }).await;
    let old = f.pool().await;
    // Actual pre-fix runner behavior on an unprepared DB, not fabricated rows.
    MIGRATOR.run(&old).await.unwrap();
    let authority = history(&old, "public").await;
    assert_ne!(authority.0, 0);
    assert_eq!(history(&old, "ferrex").await.0, 0);
    let ids = seed(&old).await;
    let before = application(&old).await;
    old.close().await;
    let old = f.pool().await;
    if with_shadow {
        let error = MIGRATOR.run(&old).await.unwrap_err();
        assert!(error.to_string().contains("migration 16"), "{error}");
        assert_eq!(application(&old).await, before);
    }
    let shadow = history(&old, "ferrex").await;
    old.close().await;
    let db = f.database().await;
    if with_shadow {
        // Reject the second move after the shadow has moved: PostgreSQL must
        // roll back the archive namespace and both ledger identities together.
        sqlx::raw_sql("CREATE FUNCTION public.reject_authority_rehome() RETURNS event_trigger LANGUAGE plpgsql AS $$ BEGIN IF current_query() LIKE 'ALTER TABLE public._sqlx_migrations%' THEN RAISE EXCEPTION 'injected authority move failure'; END IF; END $$; CREATE EVENT TRIGGER reject_authority_rehome ON ddl_command_start WHEN TAG IN ('ALTER TABLE') EXECUTE FUNCTION public.reject_authority_rehome()")
            .execute(db.pool()).await.unwrap();
        let error = db.initialize_schema().await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("injected authority move failure"),
            "{error}"
        );
        assert_eq!(history(db.pool(), "public").await, authority);
        assert_eq!(history(db.pool(), "ferrex").await, shadow);
        assert_eq!(history(db.pool(), "ferrex_migration_recovery").await.0, 0);
        assert_eq!(application(db.pool()).await, before);
        sqlx::raw_sql("DROP EVENT TRIGGER reject_authority_rehome; DROP FUNCTION public.reject_authority_rehome()")
            .execute(db.pool()).await.unwrap();
    }
    db.initialize_schema().await.unwrap();
    assert_eq!(
        history(db.pool(), "ferrex").await,
        authority,
        "authority OID and every metadata field preserved"
    );
    assert_eq!(history(db.pool(), "public").await.0, 0);
    if with_shadow {
        assert_eq!(
            history(db.pool(), "ferrex_migration_recovery").await,
            shadow
        );
    }
    assert_eq!(application(db.pool()).await, before);
    verify_receipt(db.pool(), ids).await;
    db.pool().close().await;
    drop(db);
    let db = f.database().await;
    db.initialize_schema().await.unwrap();
    assert_eq!(history(db.pool(), "ferrex").await, authority);
    assert_eq!(application(db.pool()).await, before);
    verify_receipt(db.pool(), ids).await;
    db.pool().close().await;
    f.cleanup().await;
}
#[tokio::test]
async fn complete_public_authority_is_rehomed_without_fabricating_history() {
    recover_legacy(false).await;
}
#[tokio::test]
async fn real_failed_restart_shadow_is_archived_and_receipts_survive_recovery_restart()
 {
    recover_legacy(true).await;
}

#[tokio::test]
async fn incomplete_legacy_authority_refuses_before_any_schema_or_history_change()
 {
    let f = Fixture::new("incomplete").await;
    let old = f.pool().await;
    predecessor().run(&old).await.unwrap();
    let before = history(&old, "public").await;
    assert_eq!(history(&old, "ferrex").await.0, 0);
    old.close().await;
    let db = f.database().await;
    let e = db.initialize_schema().await.unwrap_err();
    assert!(e.to_string().contains("public_authority_incomplete"), "{e}");
    assert_eq!(history(db.pool(), "public").await, before);
    assert_eq!(history(db.pool(), "ferrex").await.0, 0);
    assert_eq!(history(db.pool(), "ferrex_migration_recovery").await.0, 0);
    db.pool().close().await;
    f.cleanup().await;
}

#[tokio::test]
async fn checksum_and_unknown_expectations_refuse_without_ledger_mutation() {
    let f = Fixture::new("refusals").await;
    let db = f.database().await;
    db.initialize_schema().await.unwrap();
    let pool = db.pool();
    let before = history(pool, "ferrex").await;
    let mut changed = MIGRATOR.iter().cloned().collect::<Vec<_>>();
    changed[0].checksum = Cow::Owned(vec![0; 48]);
    let bad = Migrator {
        migrations: Cow::Owned(changed),
        ..Migrator::DEFAULT
    };
    let e =
        catalog_migrations::run_guarded(pool.acquire().await.unwrap(), &bad)
            .await
            .unwrap_err();
    assert!(
        matches!(e, sqlx::migrate::MigrateError::VersionMismatch(1)),
        "{e}"
    );
    assert_eq!(history(pool, "ferrex").await, before);
    let e = catalog_migrations::run_guarded(
        pool.acquire().await.unwrap(),
        &predecessor(),
    )
    .await
    .unwrap_err();
    assert!(e.to_string().contains("63"), "{e}");
    assert_eq!(history(pool, "ferrex").await, before);
    pool.close().await;
    f.cleanup().await;
}

#[tokio::test]
async fn pending_bootstrap_still_refuses_a_live_legacy_worker() {
    let f = Fixture::new("worker").await;
    let pool = f.pool().await;
    let mut owner = pool.acquire().await.unwrap();
    sqlx::query("SELECT pg_advisory_lock(764835091234)")
        .execute(&mut *owner)
        .await
        .unwrap();
    let db = f.database().await;
    let e = db.initialize_schema().await.unwrap_err();
    assert!(
        e.to_string().contains("catalog_schema_worker_active"),
        "{e}"
    );
    assert_eq!(history(db.pool(), "ferrex").await.0, 0);
    assert_eq!(history(db.pool(), "public").await.0, 0);
    drop(owner);
    pool.close().await;
    db.pool().close().await;
    f.cleanup().await;
}

/// Rehearse the version directly preceding catalog families. Retain both
/// roots, the scan command receipt, direct progress and the selected file,
/// including an offline file. Reopening the database must never clone history.
#[tokio::test]
async fn catalog_upgrade_keeps_ownership_offline_membership_and_resume() {
    let f = Fixture::new("catalog").await;
    let old = f.pool().await;
    sqlx::query("CREATE SCHEMA ferrex")
        .execute(&old)
        .await
        .unwrap();
    let pre_catalog = Migrator {
        migrations: Cow::Owned(
            MIGRATOR
                .iter()
                .take_while(|m| m.description != "catalog library families")
                .cloned()
                .collect(),
        ),
        ..Migrator::DEFAULT
    };
    assert!(pre_catalog.iter().count() < MIGRATOR.iter().count());
    pre_catalog.run(&old).await.unwrap();
    let ids = seed(&old).await;
    let (actor, library, _, _) = ids;
    let file = Uuid::new_v4();
    let film = Uuid::new_v4();
    let other = Uuid::new_v4();
    sqlx::query("UPDATE libraries SET paths=ARRAY['/synthetic/bootstrap','/synthetic/annex'] WHERE id=$1")
        .bind(library.0).execute(&old).await.unwrap();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Restricted','tvshows',ARRAY['/synthetic/other'])")
        .bind(other).execute(&old).await.unwrap();
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1")
        .bind(actor).execute(&old).await.unwrap();
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)")
        .bind(actor).bind(library.0).execute(&old).await.unwrap();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,is_available)
        VALUES($1,$2,$3,'movie','/synthetic/annex/A.mkv','A.mkv',10,false)")
        .bind(file).bind(library.0).bind(film).execute(&old).await.unwrap();
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id)
        VALUES($1,$2,$3,4001,'Offline',1)")
        .bind(film).bind(library.0).bind(file).execute(&old).await.unwrap();
    // The direct resume ledger can contain a legacy file alias.
    sqlx::query("INSERT INTO user_resume_movies(user_id,media_uuid,media_type,position,duration,last_watched)
        VALUES($1,$2,0,18.5,90,12345)")
        .bind(actor).bind(file).execute(&old).await.unwrap();
    // Compare complete rows on both restarts. Only the later migrations'
    // explicit defaults may be added. In particular, a legacy bookmark
    // cannot claim an ending on a cut it has never identified.
    let mut expected = catalog_inputs(&old).await;
    for row in expected["libraries"].as_array_mut().unwrap() {
        row["private_owner_id"] = serde_json::Value::Null;
        row["anime_profile"] = false.into();
        row["music_lookup"] = false.into();
        row["anime_lookup"] = serde_json::Value::Null;
    }
    for row in expected["movies"].as_array_mut().unwrap() {
        row["local_watch_id"] = serde_json::Value::Null;
    }
    for row in expected["resume"].as_array_mut().unwrap() {
        row["ending_file_id"] = serde_json::Value::Null;
        row["ending_source_revision"] = serde_json::Value::Null;
    }
    let ledger = history(&old, "ferrex").await;
    old.close().await;
    for _ in 0..2 {
        let db = f.database().await;
        db.initialize_schema().await.unwrap();
        let pool = db.pool();
        let after = history(pool, "ferrex").await;
        assert_eq!(after.0, ledger.0);
        assert_eq!(
            &after.1.as_array().unwrap()[..ledger.1.as_array().unwrap().len()],
            ledger.1.as_array().unwrap()
        );
        assert_eq!(catalog_inputs(pool).await, expected);
        verify_receipt(pool, ids).await;
        let allowed: Vec<Uuid> =
            sqlx::query_scalar("SELECT ferrex.content_library_ids($1)")
                .bind(actor)
                .fetch_one(pool)
                .await
                .unwrap();
        assert_eq!(allowed, vec![library.0]);
        let files:Vec<(Uuid,Uuid,Uuid,bool,bool)>=sqlx::query_as(
            "SELECT library_id,item_id,asset_id,available,film_file FROM ferrex.catalog_manifest_parts")
            .fetch_all(pool).await.unwrap();
        assert_eq!(files, vec![(library.0, film, file, false, true)]);
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM ferrex.catalog_positions")
                .fetch_one(pool)
                .await
                .unwrap();
        assert_eq!(count, 0);
        db.pool().close().await;
    }
    f.cleanup().await;
}

async fn catalog_inputs(pool: &PgPool) -> serde_json::Value {
    sqlx::query_scalar("SELECT jsonb_build_object(
         'libraries',(SELECT jsonb_agg(to_jsonb(l) ORDER BY id) FROM ferrex.libraries l),
         'policy',(SELECT jsonb_agg(to_jsonb(p) ORDER BY account_id) FROM ferrex.account_content_policies p),
         'grants',(SELECT jsonb_agg(to_jsonb(g) ORDER BY account_id,library_id) FROM ferrex.account_library_grants g),
         'movies',(SELECT jsonb_agg(to_jsonb(m) ORDER BY id) FROM ferrex.movie_references m),
         'files',(SELECT jsonb_agg(to_jsonb(f) ORDER BY id) FROM ferrex.media_files f),
         'resume',(SELECT jsonb_agg(to_jsonb(r) ORDER BY user_id,media_uuid) FROM ferrex.user_resume_movies r))")
        .fetch_one(pool).await.unwrap()
}
