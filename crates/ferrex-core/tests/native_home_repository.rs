//! Isolated PostgreSQL checks for Home authority, persistence and copy races.
use anyhow::Result;
use ferrex_core::{
    api::types::{content_access::UpdateContentAccessRequest, home::*},
    database::{
        repositories::{
            content_access::PostgresContentAccessRepository,
            home::{HomeError, HomeRepository},
        },
        repository_ports::content_access::ContentAccessRepository,
    },
    domain::{
        content_access::AuthorizedCorpus,
        home::{HomeCatalog, HomeDefinition, HomeRuleKind},
    },
    types::{LibraryId, MediaID, MovieID},
};
use sqlx::PgPool;
use std::sync::Arc;
use uuid::Uuid;
fn catalog(extra: bool) -> Arc<HomeCatalog> {
    let mut defs = vec![HomeDefinition {
        row_key: "fixture_movies".into(),
        title: "Fixture movies".into(),
        reason: "Synthetic recency fixture".into(),
        rule: HomeRuleKind::RecentlyAddedMovies,
        requires_taste_consent: false,
    }];
    if extra {
        defs.push(HomeDefinition {
            row_key: "fixture_series".into(),
            title: "Fixture series".into(),
            reason: "Synthetic series".into(),
            rule: HomeRuleKind::RecentlyAddedSeries,
            requires_taste_consent: false,
        });
    }
    Arc::new(HomeCatalog::new(defs).unwrap())
}
async fn account(pool: &PgPool) -> Result<AuthorizedCorpus> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,$2)")
        .bind(id)
        .bind(id.to_string())
        .execute(pool)
        .await?;
    Ok(PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(id)
        .await?)
}
async fn library(pool: &PgPool) -> Result<LibraryId> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'movies',ARRAY[$2])").bind(id).bind(id.to_string()).execute(pool).await?;
    Ok(LibraryId(id))
}
async fn movie(
    pool: &PgPool,
    lib: LibraryId,
    title: &str,
    tmdb: i64,
    age: i32,
) -> Result<MediaID> {
    let id = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,discovered_at) VALUES($1,$2,$3,'movie',$4,$4,10,now()-make_interval(days=>$5))").bind(file).bind(lib.0).bind(id).bind(id.to_string()).bind(age).execute(pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,$4,$5,1)").bind(id).bind(lib.0).bind(file).bind(tmdb).bind(title).execute(pool).await?;
    Ok(MediaID::Movie(MovieID(id)))
}
async fn restrict(
    pool: &PgPool,
    c: &AuthorizedCorpus,
    libs: Vec<LibraryId>,
) -> Result<AuthorizedCorpus> {
    let repo = PostgresContentAccessRepository::new(pool.clone());
    repo.update_policy(
        c.account_id(),
        c.account_id(),
        UpdateContentAccessRequest {
            expected_revision: c.policy_revision(),
            all_libraries: false,
            library_ids: libs,
        },
    )
    .await?;
    Ok(repo.resolve_corpus(c.account_id()).await?)
}
fn copy_request(cat: &HomeCatalog) -> HomeCopyRequest {
    HomeCopyRequest {
        schema_version: 1,
        request_id: Uuid::now_v7(),
        expected_catalog_revision: cat.revision().into(),
        title: "My independent fixture".into(),
    }
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn authority_is_applied_before_limit_and_completed_titles_remain_eligible(
    pool: PgPool,
) -> Result<()> {
    let c = account(&pool).await?;
    let allowed = library(&pool).await?;
    let hidden = library(&pool).await?;
    let visible = movie(&pool, allowed, "Allowed older title", 10, 10).await?;
    for n in 0..5 {
        movie(&pool, hidden, "PRIVATE NEWER", 20 + n, 0).await?;
    }
    let c = restrict(&pool, &c, vec![allowed]).await?;
    let cat = catalog(false);
    let repo = HomeRepository::new(pool.clone(), cat);
    let (_, _, items) = repo.evaluate(&c, "fixture_movies", 1).await?;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].media_id, visible);
    sqlx::query("INSERT INTO user_completed_media(user_id,media_uuid,media_type,completed_at) VALUES($1,$2,0,100)").bind(c.account_id()).bind(*visible.as_uuid()).execute(&pool).await?;
    assert_eq!(
        repo.evaluate(&c, "fixture_movies", 1).await?.2[0].media_id,
        visible
    );
    let empty = restrict(&pool, &c, vec![]).await?;
    assert!(
        repo.evaluate(&empty, "fixture_movies", 20)
            .await?
            .2
            .is_empty()
    );
    assert!(matches!(
        repo.evaluate(&c, "fixture_movies", 20).await,
        Err(HomeError::Conflict("home_authority_changed"))
    ));
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn layout_cas_replay_account_isolation_and_catalog_refresh_preserve_overrides(
    pool: PgPool,
) -> Result<()> {
    let c = account(&pool).await?;
    let other = account(&pool).await?;
    let cat = catalog(false);
    let repo = HomeRepository::new(pool.clone(), cat.clone());
    let (_, mut prefs) = repo.preferences(&c).await?;
    prefs[1].hidden = true;
    prefs[1].pinned = true;
    let r = HomeLayoutRequest {
        schema_version: 1,
        mutation_id: Uuid::now_v7(),
        expected_revision: 0,
        expected_catalog_revision: cat.revision().into(),
        rows: prefs.clone(),
    };
    let mut competing = r.clone();
    competing.mutation_id = Uuid::now_v7();
    let (a, b) = tokio::join!(
        repo.layout(&c, r.clone()),
        repo.layout(&c, competing.clone())
    );
    assert_eq!(a.is_ok() as usize + b.is_ok() as usize, 1);
    let winner = if a.is_ok() { r.clone() } else { competing };
    assert!(repo.layout(&c, winner).await?.replayed);
    assert!(!repo.preferences(&other).await?.1[1].hidden);
    let upgraded = HomeRepository::new(pool.clone(), catalog(true));
    let (revision, merged) = upgraded.preferences(&c).await?;
    assert!(
        merged
            .iter()
            .find(|p| p.row_key == "fixture_movies")
            .unwrap()
            .hidden
    );
    assert_eq!(merged.len(), 3);
    let mut stale = r;
    stale.mutation_id = Uuid::now_v7();
    stale.expected_revision = revision;
    assert!(matches!(
        upgraded.layout(&c, stale).await,
        Err(HomeError::Conflict("home_catalog_conflict"))
    ));
    // Retiring a descriptor doesn't delete its account override; bringing it back restores it.
    let none =
        HomeRepository::new(pool.clone(), Arc::new(HomeCatalog::production()));
    let (v, rows) = none.preferences(&c).await?;
    none.layout(
        &c,
        HomeLayoutRequest {
            schema_version: 1,
            mutation_id: Uuid::now_v7(),
            expected_revision: v,
            expected_catalog_revision: none.catalog().revision().into(),
            rows,
        },
    )
    .await?;
    assert!(
        repo.preferences(&c)
            .await?
            .1
            .iter()
            .find(|p| p.row_key == "fixture_movies")
            .unwrap()
            .hidden
    );
    let (_id, _hash, _) = repo.evaluate(&c, "fixture_movies", 20).await?;
    assert!(
        repo.preferences(&c)
            .await?
            .1
            .iter()
            .find(|p| p.row_key == "fixture_movies")
            .unwrap()
            .hidden
    );
    let mut taste = cat.definitions().next().unwrap().clone();
    taste.row_key = "taste_fixture".into();
    taste.requires_taste_consent = true;
    let taste = HomeCatalog::new(vec![taste])?;
    assert_eq!(taste.preferences(&[]).len(), 1);
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn detached_copy_is_atomic_idempotent_private_and_never_recreated(
    pool: PgPool,
) -> Result<()> {
    let c = account(&pool).await?;
    let lib = library(&pool).await?;
    let c = restrict(&pool, &c, vec![lib]).await?;
    let cat = catalog(false);
    let repo = HomeRepository::new(pool.clone(), cat.clone());
    let request = copy_request(&cat);
    let (a, b) = tokio::join!(
        repo.copy(&c, "fixture_movies", request.clone()),
        repo.copy(&c, "fixture_movies", request.clone())
    );
    let a = a?;
    let b = b?;
    assert_eq!(a.collection_id, b.collection_id);
    let id = a.collection_id.unwrap();
    let row:(Uuid,String,serde_json::Value)=sqlx::query_as("SELECT cd.owner_user_id,cd.visibility::text,r.rule_json FROM collection_definitions cd JOIN collection_dynamic_rules r ON r.collection_id=cd.id WHERE cd.id=$1").bind(id.0).fetch_one(&pool).await?;
    assert_eq!(row.0, c.account_id());
    assert_eq!(row.1, "private");
    assert!(!row.2.to_string().contains(&lib.0.to_string()));
    let (source, _, _) = repo.evaluate(&c, "fixture_movies", 20).await?;
    sqlx::query("UPDATE collection_dynamic_rules SET rule_json=jsonb_set(rule_json,'{limit,max_items}','1') WHERE collection_id=$1").bind(source.0).execute(&pool).await?;
    let unchanged: serde_json::Value = sqlx::query_scalar(
        "SELECT rule_json FROM collection_dynamic_rules WHERE collection_id=$1",
    )
    .bind(id.0)
    .fetch_one(&pool)
    .await?;
    assert_eq!(row.2, unchanged);
    let mut changed = request.clone();
    changed.title = "different".into();
    assert!(matches!(
        repo.copy(&c, "fixture_movies", changed).await,
        Err(HomeError::Conflict("home_copy_conflict"))
    ));
    // The owning private copy remains editable by the existing rule storage contract.
    sqlx::query("UPDATE collection_definitions SET title='Edited copy',revision=revision+1 WHERE id=$1").bind(id.0).execute(&pool).await?;
    assert_eq!(
        repo.copy(&c, "fixture_movies", request.clone())
            .await?
            .collection_revision,
        Some(a.collection_revision.unwrap() + 1)
    );
    sqlx::query("DELETE FROM collection_definitions WHERE id=$1")
        .bind(id.0)
        .execute(&pool)
        .await?;
    assert_eq!(
        repo.copy(&c, "fixture_movies", request).await?.outcome,
        HomeCopyOutcome::Unavailable
    );
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn rule_insert_failure_rolls_back_definition_and_receipt(
    pool: PgPool,
) -> Result<()> {
    let c = account(&pool).await?;
    let cat = catalog(false);
    let repo = HomeRepository::new(pool.clone(), cat.clone());
    sqlx::raw_sql("CREATE FUNCTION reject_home_fixture_rule() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'fixture rule failure'; END $$; CREATE TRIGGER reject_home_fixture_rule BEFORE INSERT ON collection_dynamic_rules FOR EACH ROW EXECUTE FUNCTION reject_home_fixture_rule();").execute(&pool).await?;
    assert!(
        repo.copy(&c, "fixture_movies", copy_request(&cat))
            .await
            .is_err()
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM collection_definitions"
        )
        .fetch_one(&pool)
        .await?,
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM native_home_copy_requests"
        )
        .fetch_one(&pool)
        .await?,
        0
    );
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn bounded_large_catalog_measurement(pool: PgPool) -> Result<()> {
    let c = account(&pool).await?;
    let lib = library(&pool).await?;
    sqlx::query("WITH data AS MATERIALIZED (SELECT uuidv7() AS id,uuidv7() AS file,n FROM generate_series(1,10000) n), files AS (INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) SELECT file,$1,id,'movie','/home-benchmark/'||n,n::text,10 FROM data RETURNING id) INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) SELECT d.id,$1,d.file,d.n,'Synthetic title '||d.n,1 FROM data d JOIN files f ON f.id=d.file").bind(lib.0).execute(&pool).await?;
    let c = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(c.account_id())
        .await?;
    let repo = HomeRepository::new(pool.clone(), catalog(false));
    for sample in 1..=2 {
        let start = std::time::Instant::now();
        let (_, _, items) = repo.evaluate(&c, "fixture_movies", 20).await?;
        assert_eq!(items.len(), 20);
        eprintln!(
            "HOME_H1_MEASUREMENT authorized_movies=10000 returned=20 sample={sample} elapsed_ms={}",
            start.elapsed().as_millis()
        );
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn single_connection_pool_evaluates_and_rejects_midflight_revocation(
    pool: PgPool,
) -> Result<()> {
    use std::time::Duration;
    let c = account(&pool).await?;
    let lib = library(&pool).await?;
    let visible = movie(&pool, lib, "Visible", 81, 0).await?;
    let c = restrict(&pool, &c, vec![lib]).await?;
    let single = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(2))
        .connect_with(
            (*pool.connect_options())
                .clone()
                .application_name("home-constrained-pool"),
        )
        .await?;
    let repo = HomeRepository::new(single.clone(), catalog(false));
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        repo.evaluate(&c, "fixture_movies", 20),
    )
    .await??;
    assert_eq!(result.2.len(), 1);
    assert_eq!(result.2[0].media_id, visible);

    // Hold seeding after the initial authority check, then revoke through the
    // independent fixture pool. The final authority check must reject results.
    let mut blocked = pool.begin().await?;
    sqlx::query("LOCK TABLE collection_definitions IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocked)
        .await?;
    let worker_repo = repo.clone();
    let worker_corpus = c.clone();
    let worker = tokio::spawn(async move {
        worker_repo
            .evaluate(&worker_corpus, "fixture_movies", 20)
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE application_name='home-constrained-pool' AND wait_event_type='Lock')",
            )
            .fetch_one(&pool)
            .await?;
            if waiting {
                break Ok::<_, sqlx::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await??;
    restrict(&pool, &c, vec![]).await?;
    blocked.rollback().await?;
    let result = tokio::time::timeout(Duration::from_secs(5), worker).await??;
    assert!(matches!(
        result,
        Err(HomeError::Conflict("home_authority_changed"))
    ));
    single.close().await;
    Ok(())
}
