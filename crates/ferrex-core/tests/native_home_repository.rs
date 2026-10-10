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
        suggestion_action: Some(HomeSuggestionAction::SaveChoices),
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
    assert!(repo.preferences(&other).await?.1[1].hidden);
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
        HomeRepository::new(pool.clone(), Arc::new(HomeCatalog::new(vec![])?));
    let (v, rows) = none.preferences(&c).await?;
    none.layout(
        &c,
        HomeLayoutRequest {
            schema_version: 1,
            mutation_id: Uuid::now_v7(),
            expected_revision: v,
            expected_catalog_revision: none.catalog().revision().into(),
            rows,
            suggestion_action: None,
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

#[test]
fn enrollment_wire_support_is_explicit_and_old_hashes_stay_identical()
-> Result<()> {
    use ferrex_core::application::lab_selection::canonical_hash;
    use serde::{Deserialize, Serialize};
    use serde_json::json;
    #[derive(Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct H1Layout {
        schema_version: u32,
        mutation_id: Uuid,
        expected_revision: i64,
        expected_catalog_revision: String,
        rows: Vec<HomePreference>,
    }
    let old = H1Layout {
        schema_version: 1,
        mutation_id: Uuid::now_v7(),
        expected_revision: 0,
        expected_catalog_revision: "old".into(),
        rows: vec![],
    };
    let mut current: HomeLayoutRequest =
        serde_json::from_value(serde_json::to_value(&old)?)?;
    assert!(current.suggestion_action.is_none());
    assert_eq!(canonical_hash(&old)?, canonical_hash(&current)?);
    serde_json::from_value::<H1Layout>(serde_json::to_value(&current)?)?;
    current.suggestion_action = Some(HomeSuggestionAction::SaveChoices);
    assert!(
        serde_json::from_value::<H1Layout>(serde_json::to_value(&current)?)
            .is_err()
    );
    let mut response = json!({"schema_version":1,"server_id":Uuid::now_v7(),
        "authority":{"policy_revision":0,"corpus_revision":0},"catalog_status":"unconfigured",
        "catalog_revision":"old","layout_revision":0,"taste":{"supported":false,"enabled":false},"rows":[]});
    let old: HomeResponse = serde_json::from_value(response.clone())?;
    assert!(old.suggestions.is_none());
    response["suggestions"] =
        json!({"version":2,"enrollment":{"future":"shape"}});
    let unknown: HomeResponse = serde_json::from_value(response.clone())?;
    assert!(unknown.suggestions.unwrap().v1().is_none());
    response["suggestions"] = serde_json::to_value(HomeSuggestions::new(
        HomeSuggestionEnrollment::Pending,
        vec!["movies_up_to_90".into()],
    ))?;
    let supported: HomeResponse = serde_json::from_value(response)?;
    assert_eq!(
        supported.suggestions.unwrap().v1().unwrap().enrollment,
        HomeSuggestionEnrollment::Pending
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn enrollment_skip_save_zero_races_replay_and_refresh_preserve_choices(
    pool: PgPool,
) -> Result<()> {
    let c = account(&pool).await?;
    let cat = Arc::new(HomeCatalog::production());
    let repo = HomeRepository::new(pool.clone(), cat.clone());
    let (revision, rows, state) = repo.snapshot(&c).await?;
    assert_eq!(revision, 0);
    assert_eq!(state, HomeSuggestionEnrollment::Pending);
    assert_eq!(rows.len(), 9);
    assert!(rows.iter().skip(1).all(|r| r.hidden));
    assert_eq!(
        cat.recommendations(),
        vec![
            "movies_up_to_90",
            "documentaries_75_to_120",
            "movies_1980s",
            "comedy_series"
        ]
    );
    // Copying an offered, unselected rule does not enroll or enable it.
    let copy = repo.copy(&c, "movies_up_to_90", copy_request(&cat)).await?;
    assert!(copy.collection_id.is_some());
    assert_eq!(
        repo.snapshot(&c).await?.2,
        HomeSuggestionEnrollment::Pending
    );
    let mut request = HomeLayoutRequest {
        schema_version: 1,
        mutation_id: Uuid::now_v7(),
        expected_revision: revision,
        expected_catalog_revision: cat.revision().into(),
        rows,
        suggestion_action: None,
    };
    request.rows[1].hidden = false;
    assert!(matches!(
        repo.layout(&c, request.clone()).await,
        Err(HomeError::Invalid("home_suggestions_need_choices"))
    ));
    request.suggestion_action = Some(HomeSuggestionAction::Skip);
    assert!(matches!(
        repo.layout(&c, request.clone()).await,
        Err(HomeError::Invalid("home_skip_requires_hidden_suggestions"))
    ));
    request.rows[1].hidden = true;
    let skipped = repo.layout(&c, request.clone()).await?;
    assert_eq!(
        skipped.suggestion_enrollment,
        Some(HomeSuggestionEnrollment::Skipped)
    );
    assert!(repo.layout(&c, request.clone()).await?.replayed);
    let mut save = request.clone();
    save.mutation_id = Uuid::now_v7();
    save.expected_revision = skipped.layout_revision;
    save.suggestion_action = Some(HomeSuggestionAction::SaveChoices);
    for row in &mut save.rows {
        if cat.recommendations().contains(&row.row_key) {
            row.hidden = false;
        }
    }
    let selected = repo.layout(&c, save.clone()).await?;
    assert_eq!(selected.rows.iter().filter(|r| !r.hidden).count(), 5);
    assert_eq!(
        selected.suggestion_enrollment,
        Some(HomeSuggestionEnrollment::Configured)
    );
    // Old Skip acknowledgement cannot undo the newer Save.
    let replay = repo.layout(&c, request.clone()).await?;
    assert_eq!(
        replay.suggestion_enrollment,
        Some(HomeSuggestionEnrollment::Configured)
    );
    assert_eq!(replay.rows, selected.rows);
    request.mutation_id = Uuid::now_v7();
    request.expected_revision = selected.layout_revision;
    assert!(matches!(
        repo.layout(&c, request).await,
        Err(HomeError::Conflict("home_suggestions_already_configured"))
    ));
    save.mutation_id = Uuid::now_v7();
    save.expected_revision = selected.layout_revision;
    for row in &mut save.rows {
        if row.row_key != "continue_watching" {
            row.hidden = true;
        }
    }
    let zero = repo.layout(&c, save.clone()).await?;
    assert_eq!(
        zero.suggestion_enrollment,
        Some(HomeSuggestionEnrollment::Configured)
    );
    assert_eq!(zero.rows.iter().filter(|r| !r.hidden).count(), 1);
    let refreshed =
        HomeRepository::new(pool.clone(), Arc::new(HomeCatalog::production()));
    assert_eq!(refreshed.snapshot(&c).await?.1, zero.rows);
    // Competing initial Skip / Save serializes on one layout fence.
    let other = account(&pool).await?;
    let mut skip = save.clone();
    skip.mutation_id = Uuid::now_v7();
    skip.expected_revision = 0;
    skip.suggestion_action = Some(HomeSuggestionAction::Skip);
    let mut competing = skip.clone();
    competing.mutation_id = Uuid::now_v7();
    competing.suggestion_action = Some(HomeSuggestionAction::SaveChoices);
    competing.rows[1].hidden = false;
    let (a, b) =
        tokio::join!(repo.layout(&other, skip), repo.layout(&other, competing));
    assert_eq!(a.is_ok() as u8 + b.is_ok() as u8, 1);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn enrollment_migration_preserves_old_layouts_and_receipt_replay(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::application::lab_selection::canonical_hash;
    let old = account(&pool).await?;
    let operational = account(&pool).await?;
    let repo =
        HomeRepository::new(pool.clone(), Arc::new(HomeCatalog::production()));
    let (_, mut rows, _) = repo.snapshot(&old).await?;
    rows[1].hidden = false;
    let request = HomeLayoutRequest {
        schema_version: 1,
        mutation_id: Uuid::now_v7(),
        expected_revision: 0,
        expected_catalog_revision: "old-catalog".into(),
        rows: rows.clone(),
        suggestion_action: None,
    };
    let receipt = HomeLayoutReceipt {
        mutation_id: request.mutation_id,
        revision: 7,
        catalog_revision: "old-catalog".into(),
    };
    repo.snapshot(&operational).await?;
    sqlx::query(
        "ALTER TABLE native_home_preferences DROP COLUMN suggestion_enrollment",
    )
    .execute(&pool)
    .await?;
    sqlx::query("UPDATE native_home_preferences SET rows=$2,revision=7 WHERE account_id=$1").bind(old.account_id()).bind(serde_json::to_value(&rows)?).execute(&pool).await?;
    sqlx::query("INSERT INTO native_home_layout_mutations(server_id,account_id,mutation_id,payload_hash,receipt) VALUES($1,$2,$3,$4,$5)")
        .bind(old.server_id()).bind(old.account_id()).bind(request.mutation_id).bind(canonical_hash(&request)?).bind(serde_json::to_value(receipt)?).execute(&pool).await?;
    sqlx::raw_sql(include_str!(
        "../migrations/038_native_home_suggestion_enrollment.sql"
    ))
    .execute(&pool)
    .await?;
    let snapshot = repo.snapshot(&old).await?;
    assert_eq!(snapshot.0, 7);
    assert_eq!(snapshot.1, rows);
    assert_eq!(snapshot.2, HomeSuggestionEnrollment::Configured);
    assert_eq!(
        repo.snapshot(&operational).await?.2,
        HomeSuggestionEnrollment::Pending
    );
    let replay = repo.layout(&old, request).await?;
    assert!(replay.replayed);
    assert_eq!(replay.layout_revision, 7);
    assert_eq!(
        replay.suggestion_enrollment,
        Some(HomeSuggestionEnrollment::Configured)
    );
    Ok(())
}

async fn suggestion_movie(
    pool: &PgPool,
    lib: LibraryId,
    title: &str,
    runtime: Option<i32>,
    date: Option<&str>,
    genres: &[&str],
    available: bool,
) -> Result<MediaID> {
    let tmdb = (Uuid::now_v7().as_u128() % i64::MAX as u128) as i64;
    let id = movie(pool, lib, title, tmdb, 0).await?;
    let art = Uuid::now_v7();
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'poster',$2,$3,'movie',100,150,0,0)")
        .bind(art).bind(format!("/{art}.jpg")).bind(id.as_uuid()).execute(pool).await?;
    let date = date
        .map(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d"))
        .transpose()?;
    sqlx::query("INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,runtime,release_date,primary_poster_image_id) VALUES($1,$2,1,$7,$3,$4,$5,$6)")
        .bind(id.as_uuid()).bind(lib.0).bind(title).bind(runtime).bind(date).bind(art).bind(tmdb).execute(pool).await?;
    for (i, g) in genres.iter().enumerate() {
        sqlx::query("INSERT INTO movie_genres(movie_id,library_id,batch_id,genre_id,name) VALUES($1,$2,1,$3,$4)")
            .bind(id.as_uuid()).bind(lib.0).bind(i as i64).bind(g).execute(pool).await?;
    }
    sqlx::query("UPDATE media_files SET discovered_at='2020-01-01T00:00:00Z',is_available=$2 WHERE media_id=$1")
        .bind(id.as_uuid()).bind(available).execute(pool).await?;
    Ok(id)
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn eight_suggestion_rules_match_boundaries_missing_metadata_and_stable_limits(
    pool: PgPool,
) -> Result<()> {
    let c = account(&pool).await?;
    let lib = library(&pool).await?;
    let c = restrict(&pool, &c, vec![lib]).await?;
    let fixtures: &[(&str, Option<i32>, Option<&str>, &[&str], bool)] = &[
        ("a-one", Some(1), Some("1969-01-01"), &["comedy"], true),
        (
            "b-ninety",
            Some(90),
            Some("1980-01-01"),
            &["thriller", "documentary"],
            true,
        ),
        (
            "c-comedy-max",
            Some(110),
            Some("1989-01-01"),
            &["comedy"],
            true,
        ),
        (
            "d-comedy-over",
            Some(111),
            Some("1990-01-01"),
            &["comedy"],
            true,
        ),
        ("e-thriller-max", Some(120), None, &["thriller"], true),
        (
            "f-thriller-over",
            Some(121),
            Some("2020-01-01"),
            &["thriller"],
            true,
        ),
        (
            "g-doc-min",
            Some(75),
            Some("1960-01-01"),
            &["documentary"],
            true,
        ),
        (
            "h-doc-max",
            Some(120),
            Some("2022-01-01"),
            &["documentary"],
            true,
        ),
        (
            "i-doc-under",
            Some(74),
            Some("2021-01-01"),
            &["documentary"],
            true,
        ),
        ("j-zero", Some(0), Some("1970-01-01"), &["comedy"], true),
        ("k-no-runtime", None, Some("1985-01-01"), &["comedy"], true),
        ("l-no-genres", Some(80), None, &[], true),
        (
            "m-both-genres",
            None,
            None,
            &["Science Fiction", "MYSTERY"],
            true,
        ),
        ("n-one-genre", None, None, &["science fiction"], true),
        (
            "o-unavailable",
            Some(90),
            Some("1985-01-01"),
            &[
                "comedy",
                "thriller",
                "documentary",
                "science fiction",
                "mystery",
            ],
            false,
        ),
        ("p-unknown", None, None, &[], true),
        ("q-year-one", None, Some("0001-01-01"), &[], true),
        ("r-year-zero", None, Some("0000-01-01"), &[], true),
    ];
    for (title, runtime, date, genres, available) in fixtures {
        suggestion_movie(
            &pool, lib, title, *runtime, *date, genres, *available,
        )
        .await?;
    }
    // Series genre and availability must both match; movie metadata cannot stand in for series.
    for (title, genre, available) in [
        ("Comedy available", "comedy", true),
        ("Comedy unavailable", "comedy", false),
        ("Wrong series genre", "drama", true),
    ] {
        let series = Uuid::now_v7();
        let season = Uuid::now_v7();
        let episode = Uuid::now_v7();
        let file = Uuid::now_v7();
        sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,$4,$3)").bind(series).bind(lib.0).bind(title).bind((series.as_u128() % i64::MAX as u128) as i64).execute(&pool).await?;
        sqlx::query("INSERT INTO series_genres(series_id,genre_id,name) VALUES($1,35,$2)").bind(series).bind(genre).execute(&pool).await?;
        sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,1,92,$3)").bind(season).bind(series).bind(lib.0).execute(&pool).await?;
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,is_available) VALUES($1,$2,$3,'episode',$4,$4,10,$5)").bind(file).bind(lib.0).bind(episode).bind(file.to_string()).bind(available).execute(&pool).await?;
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,1,92)").bind(episode).bind(series).bind(season).bind(file).execute(&pool).await?;
    }
    let catalog = Arc::new(HomeCatalog::production());
    let repo = HomeRepository::new(pool.clone(), catalog.clone());
    let expected: &[(&str, &[&str])] = &[
        (
            "movies_up_to_90",
            &[
                "a-one",
                "b-ninety",
                "g-doc-min",
                "i-doc-under",
                "l-no-genres",
            ],
        ),
        ("comedy_movies_up_to_110", &["a-one", "c-comedy-max"]),
        ("thrillers_90_to_120", &["b-ninety", "e-thriller-max"]),
        (
            "documentaries_75_to_120",
            &["b-ninety", "g-doc-min", "h-doc-max"],
        ),
        (
            "movies_1980s",
            &["b-ninety", "c-comedy-max", "k-no-runtime"],
        ),
        ("movies_before_1970", &["a-one", "g-doc-min", "q-year-one"]),
        ("science_fiction_mystery_movies", &["m-both-genres"]),
        ("comedy_series", &["Comedy available"]),
    ];
    for (key, expected) in expected {
        let result = repo.evaluate(&c, key, 40).await?;
        let titles: Vec<_> =
            result.2.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(&titles, expected, "{key}");
        assert_eq!(
            catalog
                .definition(key)
                .unwrap()
                .rule(c.account_id())
                .limit
                .max_items,
            Some(20)
        );
    }
    // Stable item-key tie breaking and canonical limit cannot be widened by GET.
    let mut tie_ids = vec![];
    for _ in 0..25 {
        tie_ids.push(
            suggestion_movie(&pool, lib, "000-tie", Some(50), None, &[], true)
                .await?,
        );
    }
    tie_ids.sort_by_key(|id| id.as_uuid().to_string());
    let result = repo.evaluate(&c, "movies_up_to_90", 40).await?.2;
    assert_eq!(result.len(), 20);
    assert_eq!(
        result.iter().map(|r| r.media_id).collect::<Vec<_>>(),
        tie_ids[..20]
    );
    assert_eq!(
        repo.evaluate(&c, "movies_up_to_90", 1).await?.2[0].media_id,
        tie_ids[0]
    );
    Ok(())
}
