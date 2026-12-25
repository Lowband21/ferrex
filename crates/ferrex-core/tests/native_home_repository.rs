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
async fn collections_read_home_members_without_materialization_and_follow_catalog_changes(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::types::collections::*,
        database::{
            repositories::collections::PostgresCollectionRepository,
            repository_ports::collections::{
                CollectionReadMode, CollectionRepository,
            },
        },
    };
    let c = account(&pool).await?;
    let other = account(&pool).await?;
    let allowed = library(&pool).await?;
    let hidden = library(&pool).await?;
    let first = movie(&pool, allowed, "Allowed first", 101, 10).await?;
    let second = movie(&pool, allowed, "Allowed second", 102, 20).await?;
    movie(&pool, hidden, "PRIVATE NEWER", 103, 0).await?;
    let c = restrict(&pool, &c, vec![allowed]).await?;
    let other = restrict(&pool, &other, vec![hidden]).await?;
    let home = HomeRepository::new(pool.clone(), catalog(false));
    let (id, _, home_members) = home.evaluate(&c, "fixture_movies", 20).await?;
    let (other_id, _, _) = home.evaluate(&other, "fixture_movies", 20).await?;
    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM collection_materializations WHERE collection_id=$1")
        .bind(id.0).fetch_one(&pool).await?;
    assert_eq!(
        stored, 0,
        "Home does not populate the materialized-items cache"
    );
    let repository = PostgresCollectionRepository::new(pool.clone());
    let scoped = repository.authorized(&c)?;
    let list = scoped
        .list_collections(
            ListCollectionsRequest {
                include_item_counts: true,
                ..Default::default()
            },
            CollectionReadMode::Normal,
        )
        .await?;
    assert_eq!(
        list.page.total, 1,
        "Other accounts' system definitions are not directory entries"
    );
    assert_eq!(list.collections[0].identity.id, id);
    assert_eq!(list.collections[0].item_count, 2);
    assert_eq!(
        list.collections[0].materialization.state,
        CollectionMaterializationState::Ready
    );
    assert!(
        scoped
            .get_collection_detail(
                other_id,
                Default::default(),
                CollectionReadMode::Normal
            )
            .await?
            .is_none()
    );
    let detail = scoped
        .get_collection_detail(
            id,
            GetCollectionDetailRequest {
                include_items_preview: true,
                ..Default::default()
            },
            CollectionReadMode::Normal,
        )
        .await?
        .unwrap();
    assert_eq!(detail.summary.item_count, 2);
    assert_eq!(
        detail
            .items_preview
            .iter()
            .map(|m| m.media_id)
            .collect::<Vec<_>>(),
        home_members.iter().map(|m| m.media_id).collect::<Vec<_>>()
    );
    let page = scoped
        .list_collection_items(
            id,
            ListCollectionItemsRequest {
                page: CollectionPagination {
                    cursor: None,
                    limit: 1,
                },
                availability: None,
            },
            CollectionReadMode::Normal,
        )
        .await?;
    assert_eq!(page.page.total, 2);
    assert_eq!(page.items[0].media_id, first);
    let next = scoped
        .list_collection_items(
            id,
            ListCollectionItemsRequest {
                page: CollectionPagination {
                    cursor: page.page.next_cursor,
                    limit: 1,
                },
                availability: None,
            },
            CollectionReadMode::Normal,
        )
        .await?;
    assert_eq!(next.items[0].media_id, second);
    assert!(next.page.next_cursor.is_none());

    // An existing global cache is neither authoritative nor overwritten with a
    // restricted caller's projection. Fresh catalog changes appear on both paths.
    repository
        .refresh_collection_rule(
            id,
            RefreshCollectionRuleRequest {
                force: true,
                ..Default::default()
            },
        )
        .await?;
    let third = movie(&pool, allowed, "New allowed title", 104, 0).await?;
    sqlx::query("UPDATE media_files SET is_available=false WHERE media_id=$1")
        .bind(*first.as_uuid())
        .execute(&pool)
        .await?;
    let live = scoped
        .list_collection_items(
            id,
            Default::default(),
            CollectionReadMode::Normal,
        )
        .await?;
    assert_eq!(
        live.items.iter().map(|m| m.media_id).collect::<Vec<_>>(),
        vec![third, second]
    );
    assert_eq!(
        home.evaluate(&c, "fixture_movies", 20)
            .await?
            .2
            .iter()
            .map(|m| m.media_id)
            .collect::<Vec<_>>(),
        vec![third, second]
    );
    let cached: i32 = sqlx::query_scalar("SELECT total_count FROM collection_materializations WHERE collection_id=$1").bind(id.0).fetch_one(&pool).await?;
    assert_eq!(cached, 3);
    let empty = restrict(&pool, &c, vec![]).await?;
    assert!(
        scoped
            .list_collection_items(
                id,
                Default::default(),
                CollectionReadMode::Normal
            )
            .await
            .is_err(),
        "A captured revoked authority must not publish members"
    );
    let empty_repo = repository.authorized(&empty)?;
    assert_eq!(
        empty_repo
            .list_collection_items(
                id,
                Default::default(),
                CollectionReadMode::Normal
            )
            .await?
            .page
            .total,
        0
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn copied_home_rules_are_readable_before_refresh_and_follow_watch_changes(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::types::{
            collections::*,
            system_collections::system_recently_added_movies_collection,
        },
        database::{
            repositories::collections::PostgresCollectionRepository,
            repository_ports::collections::{
                CollectionReadMode, CollectionRepository,
            },
        },
    };
    let c = account(&pool).await?;
    let lib = library(&pool).await?;
    let first = movie(&pool, lib, "First", 110, 0).await?;
    movie(&pool, lib, "Second", 111, 1).await?;
    let c = restrict(&pool, &c, vec![lib]).await?;
    let cat = catalog(false);
    let home = HomeRepository::new(pool.clone(), cat.clone());
    let copied = home
        .copy(&c, "fixture_movies", copy_request(&cat))
        .await?
        .collection_id
        .unwrap();
    let repository = PostgresCollectionRepository::new(pool.clone());
    let scoped = repository.authorized(&c)?;
    assert_eq!(
        scoped
            .list_collection_items(
                copied,
                Default::default(),
                CollectionReadMode::Normal
            )
            .await?
            .page
            .total,
        2
    );
    let system = system_recently_added_movies_collection(c.account_id(), None);
    repository
        .ensure_system_collections(&[system.clone()])
        .await?;
    let id: Uuid = sqlx::query_scalar(
        "SELECT id FROM collection_definitions WHERE stable_key=$1",
    )
    .bind(system.stable_key)
    .fetch_one(&pool)
    .await?;
    assert_eq!(
        scoped
            .list_collection_items(
                CollectionId(id),
                Default::default(),
                CollectionReadMode::Normal
            )
            .await?
            .page
            .total,
        2
    );
    use ferrex_core::{
        database::{
            repositories::watch_status::PostgresWatchStatusRepository,
            repository_ports::watch_status::IdentifiedWatchStatusRepository,
        },
        domain::watch::{WatchCommand, WatchCommandRequest},
    };
    PostgresWatchStatusRepository::new(pool.clone())
        .apply_watch_command_authorized(
            &c,
            &WatchCommandRequest {
                version: 1,
                command_id: Uuid::now_v7(),
                command: WatchCommand::MarkWatched {
                    media_id: first,
                    expected_revision: 0,
                },
            },
        )
        .await?;
    let current = scoped
        .list_collection_items(
            CollectionId(id),
            Default::default(),
            CollectionReadMode::Normal,
        )
        .await?;
    assert_eq!(current.page.total, 1);
    assert_ne!(current.items[0].media_id, first);
    assert_eq!(
        scoped
            .list_collection_items(
                copied,
                Default::default(),
                CollectionReadMode::Normal
            )
            .await?
            .page
            .total,
        2,
        "Home's recency rule includes completed titles"
    );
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
        repo.evaluate_many(&c, &["fixture_movies"], 20),
    )
    .await??;
    assert_eq!(result["fixture_movies"].2.len(), 1);
    assert_eq!(result["fixture_movies"].2[0].media_id, visible);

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
            .evaluate_many(&worker_corpus, &["fixture_movies"], 20)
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
    assert!(old.row_sources.is_none());
    response["row_sources"] =
        json!({"version":2,"max_rows":{"future":"shape"}});
    assert!(
        !serde_json::from_value::<HomeResponse>(response.clone())?
            .row_sources
            .unwrap()
            .supports_v1()
    );
    response.as_object_mut().unwrap().remove("row_sources");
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
    assert_eq!(rows.len(), 17);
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
    let keys = expected.iter().map(|(key, _)| *key).collect::<Vec<_>>();
    let batch = repo.evaluate_many(&c, &keys, 40).await?;
    for (key, expected) in expected {
        let result = repo.evaluate(&c, key, 40).await?;
        assert_eq!(
            batch[*key]
                .2
                .iter()
                .map(|row| row.media_id)
                .collect::<Vec<_>>(),
            result.2.iter().map(|row| row.media_id).collect::<Vec<_>>(),
            "batched ordering and limits: {key}"
        );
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

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn attachments_use_same_collection_and_replay_never_resurrects(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::domain::home::collection_row_key;
    let c = account(&pool).await?;
    let cat = Arc::new(HomeCatalog::production());
    let repo = HomeRepository::new(pool.clone(), cat.clone());
    let id = repo
        .copy(&c, "recently_added_movies", copy_request(&cat))
        .await?
        .collection_id
        .unwrap();
    let (revision, mut rows, _) = repo.snapshot(&c).await?;
    rows.push(HomePreference {
        row_key: collection_row_key(id),
        hidden: false,
        pinned: false,
        position: rows.len() as u32,
    });
    let request = HomeAttachRequest {
        schema_version: 1,
        mutation_id: Uuid::now_v7(),
        expected_revision: revision,
        expected_catalog_revision: cat.revision().into(),
        collection_id: id,
        rows,
    };
    // Ordinary layout writes cannot introduce an arbitrary source association.
    assert!(matches!(
        repo.layout(
            &c,
            HomeLayoutRequest {
                schema_version: 1,
                mutation_id: Uuid::now_v7(),
                expected_revision: revision,
                expected_catalog_revision: cat.revision().into(),
                rows: request.rows.clone(),
                suggestion_action: Some(HomeSuggestionAction::SaveChoices)
            }
        )
        .await,
        Err(HomeError::Invalid(_))
    ));
    let (a, b) = tokio::join!(
        repo.attach(&c, request.clone()),
        repo.attach(&c, request.clone())
    );
    let a = a?;
    let b = b?;
    assert_eq!(
        serde_json::to_value(&a.layout.receipt)?,
        serde_json::to_value(&b.layout.receipt)?
    );
    assert!(a.source_present && b.source_present);
    assert_eq!(a.layout.rows.len(), 18);
    assert_ne!(a.layout.catalog_revision, cat.revision());
    assert!(matches!(
        repo.attach(
            &c,
            HomeAttachRequest {
                mutation_id: Uuid::now_v7(),
                ..request.clone()
            }
        )
        .await,
        Err(HomeError::Conflict(_))
    ));
    let other = account(&pool).await?;
    let (_, mut other_rows, _) = repo.snapshot(&other).await?;
    other_rows.push(HomePreference {
        row_key: collection_row_key(id),
        hidden: false,
        pinned: false,
        position: other_rows.len() as u32,
    });
    assert!(matches!(
        repo.attach(
            &other,
            HomeAttachRequest {
                rows: other_rows,
                ..request.clone()
            }
        )
        .await,
        Err(HomeError::NotFound)
    ));
    sqlx::query("UPDATE collection_definitions SET title='Same collection edited',revision=revision+1 WHERE id=$1").bind(id.0).execute(&pool).await?;
    let source = repo.collection_snapshot(&c, id, None).await?.unwrap();
    assert_eq!(source.collection_id, id);
    assert_eq!(source.title, "Same collection edited");
    assert!(source.items.is_empty() && source.membership_fingerprint.is_none());
    assert_eq!(
        cat.revision_for(&repo.snapshot(&c).await?.1),
        a.layout.catalog_revision
    );
    // Removing an unavailable source is allowed; its old attach receipt cannot recreate it.
    sqlx::query("UPDATE collection_definitions SET archived_at=now(),revision=revision+1 WHERE id=$1").bind(id.0).execute(&pool).await?;
    assert!(repo.collection_snapshot(&c, id, None).await?.is_none());
    let detach = HomeDetachRequest {
        schema_version: 1,
        mutation_id: Uuid::now_v7(),
        expected_revision: a.layout.layout_revision,
        expected_catalog_revision: a.layout.catalog_revision,
        collection_id: id,
    };
    let removed = repo.detach(&c, detach.clone()).await?;
    assert!(!removed.source_present);
    assert_eq!(removed.layout.rows.len(), 17);
    assert_eq!(removed.layout.catalog_revision, cat.revision());
    assert!(repo.detach(&c, detach).await?.layout.replayed);
    let replay = repo.attach(&c, request).await?;
    assert!(replay.layout.replayed && !replay.source_present);
    assert_eq!(
        serde_json::to_value(&replay.layout.receipt)?,
        serde_json::to_value(&a.layout.receipt)?
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn attached_dynamic_source_is_fresh_authorized_and_one_connection_safe(
    pool: PgPool,
) -> Result<()> {
    let c = account(&pool).await?;
    let allowed = library(&pool).await?;
    let forbidden = library(&pool).await?;
    let first = movie(&pool, allowed, "Allowed", 301, 2).await?;
    movie(&pool, forbidden, "Forbidden newer", 302, 0).await?;
    let c = restrict(&pool, &c, vec![allowed]).await?;
    let cat = catalog(false);
    let repo = HomeRepository::new(pool.clone(), cat.clone());
    let id = repo
        .copy(&c, "fixture_movies", copy_request(&cat))
        .await?
        .collection_id
        .unwrap();
    let single = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with((*pool.connect_options()).clone())
        .await?;
    let repo = HomeRepository::new(single.clone(), cat);
    let source = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        repo.collection_snapshot(&c, id, Some(1)),
    )
    .await??
    .unwrap();
    assert_eq!(source.items.len(), 1);
    assert_eq!(source.items[0].media_id, first);
    let again = repo.collection_snapshot(&c, id, Some(1)).await?.unwrap();
    assert_eq!(again.membership_fingerprint, source.membership_fingerprint);
    let newer = movie(&pool, allowed, "Fresh permitted", 303, 0).await?;
    let fresh = repo.collection_snapshot(&c, id, Some(1)).await?.unwrap();
    assert_eq!(fresh.items[0].media_id, newer);
    assert_eq!(fresh.definition_revision, source.definition_revision);
    assert_ne!(fresh.membership_fingerprint, source.membership_fingerprint);
    restrict(&pool, &c, vec![]).await?;
    assert!(matches!(
        repo.collection_snapshot(&c, id, Some(1)).await,
        Err(HomeError::Conflict(_))
    ));
    single.close().await;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn basic_movie_presets_keep_resume_boundaries_and_completed_semantics(
    pool: PgPool,
) -> Result<()> {
    let c = account(&pool).await?;
    let lib = library(&pool).await?;
    let c = restrict(&pool, &c, vec![lib]).await?;
    let mut expected = vec![];
    for (index, progress) in [1, 2, 94, 95].into_iter().enumerate() {
        let id = suggestion_movie(
            &pool,
            lib,
            &format!("Progress {progress}"),
            Some(100),
            Some("2020-01-01"),
            &[],
            true,
        )
        .await?;
        sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,0,$3,100,1234,1234)").bind(c.account_id()).bind(id.as_uuid()).bind(progress as f32).execute(&pool).await?;
        if index == 1 || index == 2 {
            expected.push(id);
        }
    }
    let completed = suggestion_movie(
        &pool,
        lib,
        "Completed newest rated",
        Some(100),
        Some("2025-01-01"),
        &[],
        true,
    )
    .await?;
    let rated = suggestion_movie(
        &pool,
        lib,
        "Rated unknown release",
        Some(100),
        None,
        &[],
        true,
    )
    .await?;
    for id in [completed, rated] {
        sqlx::query(
            "UPDATE movie_metadata SET vote_average=9 WHERE movie_id=$1",
        )
        .bind(id.as_uuid())
        .execute(&pool)
        .await?;
    }
    sqlx::query("INSERT INTO user_completed_media(user_id,media_uuid,media_type,completed_at) VALUES($1,$2,0,1234)").bind(c.account_id()).bind(completed.as_uuid()).execute(&pool).await?;
    // This fixture is a new, initialized account. Global watched state is
    // authoritative after migration 051; ordinary completion alone is history.
    sqlx::query("INSERT INTO user_global_watch_state(owner_id,canonical_media_key,is_watched,completion_count) SELECT $1,'v1:tmdb:movie:'||tmdb_id,true,1 FROM movie_references WHERE id=$2")
        .bind(c.account_id()).bind(completed.as_uuid()).execute(&pool).await?;
    let repo =
        HomeRepository::new(pool.clone(), Arc::new(HomeCatalog::production()));
    assert_eq!(
        repo.evaluate(&c, "resume_progress", 40)
            .await?
            .2
            .into_iter()
            .map(|m| m.media_id)
            .collect::<Vec<_>>(),
        expected
    );
    let released = repo.evaluate(&c, "recently_released_movies", 40).await?.2;
    assert_eq!(released.first().unwrap().media_id, completed);
    assert_eq!(released.last().unwrap().media_id, rated);
    assert!(
        repo.evaluate(&c, "recently_added_movies", 40)
            .await?
            .2
            .iter()
            .any(|m| m.media_id == completed)
    );
    assert_eq!(
        repo.evaluate(&c, "audience_rating_picks", 40)
            .await?
            .2
            .into_iter()
            .map(|m| m.media_id)
            .collect::<Vec<_>>(),
        vec![rated]
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn attached_capacity_counts_hidden_rows_and_detach_releases_slot(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::domain::home::collection_row_key;
    let c = account(&pool).await?;
    let cat = Arc::new(HomeCatalog::production());
    let repo = HomeRepository::new(pool.clone(), cat.clone());
    let mut first = None;
    let mut last_request = None;
    for index in 0..17 {
        let (revision, mut rows, _) = repo.snapshot(&c).await?;
        let catalog_revision = cat.revision_for(&rows);
        let id = repo
            .copy(
                &c,
                "recently_added_movies",
                HomeCopyRequest {
                    expected_catalog_revision: catalog_revision.clone(),
                    ..copy_request(&cat)
                },
            )
            .await?
            .collection_id
            .unwrap();
        first.get_or_insert(id);
        rows.push(HomePreference {
            row_key: collection_row_key(id),
            hidden: true,
            pinned: false,
            position: rows.len() as u32,
        });
        let request = HomeAttachRequest {
            schema_version: 1,
            mutation_id: Uuid::now_v7(),
            expected_revision: revision,
            expected_catalog_revision: catalog_revision,
            collection_id: id,
            rows,
        };
        if index < 16 {
            assert!(repo.attach(&c, request).await?.source_present);
        } else {
            assert!(repo.attach(&c, request.clone()).await.is_err());
            last_request = Some(request);
        }
    }
    let (revision, rows, _) = repo.snapshot(&c).await?;
    assert_eq!(rows.len(), 33);
    let removed = repo
        .detach(
            &c,
            HomeDetachRequest {
                schema_version: 1,
                mutation_id: Uuid::now_v7(),
                expected_revision: revision,
                expected_catalog_revision: cat.revision_for(&rows),
                collection_id: first.unwrap(),
            },
        )
        .await?;
    let mut request = last_request.unwrap();
    request.expected_revision = removed.layout.layout_revision;
    request.expected_catalog_revision = removed.layout.catalog_revision;
    request.rows = removed.layout.rows;
    request.rows.push(HomePreference {
        row_key: collection_row_key(request.collection_id),
        hidden: true,
        pinned: false,
        position: request.rows.len() as u32,
    });
    assert!(repo.attach(&c, request).await?.source_present);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn basic_series_presets_and_episode_resume_use_current_account_watch_state(
    pool: PgPool,
) -> Result<()> {
    let c = account(&pool).await?;
    let lib = library(&pool).await?;
    let c = restrict(&pool, &c, vec![lib]).await?;
    let mut series_ids = vec![];
    let mut resumed = None;
    for (index, date) in [Some("2025-01-01"), None].into_iter().enumerate() {
        let series = Uuid::now_v7();
        let season = Uuid::now_v7();
        let episode = Uuid::now_v7();
        let file = Uuid::now_v7();
        sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,$3,$4)").bind(series).bind(lib.0).bind(500_i64+index as i64).bind(format!("Series {index}")).execute(&pool).await?;
        let art = Uuid::now_v7();
        sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'poster',$2,$3,'series',100,150,0,0)").bind(art).bind(format!("/{art}.jpg")).bind(series).execute(&pool).await?;
        sqlx::query("INSERT INTO series_metadata(series_id,tmdb_id,name,first_air_date,primary_poster_image_id) VALUES($1,$2,$3,$4,$5)").bind(series).bind(500_i64+index as i64).bind(format!("Series {index}")).bind(date.map(|d|chrono::NaiveDate::parse_from_str(d,"%Y-%m-%d").unwrap())).bind(art).execute(&pool).await?;
        sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,1,$4,$3)").bind(season).bind(series).bind(lib.0).bind(500_i64+index as i64).execute(&pool).await?;
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'episode',$4,$4,10)").bind(file).bind(lib.0).bind(episode).bind(file.to_string()).execute(&pool).await?;
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,1,$5)").bind(episode).bind(series).bind(season).bind(file).bind(500_i64+index as i64).execute(&pool).await?;
        if index == 0 {
            sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,3,50,100,1234,1234)").bind(c.account_id()).bind(episode).execute(&pool).await?;
            resumed =
                Some(MediaID::Episode(ferrex_core::types::EpisodeID(episode)));
        }
        series_ids.push(MediaID::Series(ferrex_core::types::SeriesID(series)));
    }
    let repo =
        HomeRepository::new(pool.clone(), Arc::new(HomeCatalog::production()));
    assert_eq!(
        repo.evaluate(&c, "recently_released_series", 40)
            .await?
            .2
            .into_iter()
            .map(|m| m.media_id)
            .collect::<Vec<_>>(),
        series_ids
    );
    assert_eq!(
        repo.evaluate(&c, "recently_added_series", 40)
            .await?
            .2
            .len(),
        2
    );
    assert_eq!(
        repo.evaluate(&c, "continue_series", 40)
            .await?
            .2
            .into_iter()
            .map(|m| m.media_id)
            .collect::<Vec<_>>(),
        vec![series_ids[0]]
    );
    assert_eq!(
        repo.evaluate(&c, "unwatched_series", 40)
            .await?
            .2
            .into_iter()
            .map(|m| m.media_id)
            .collect::<Vec<_>>(),
        vec![series_ids[1]]
    );
    assert_eq!(
        repo.evaluate(&c, "resume_progress", 40)
            .await?
            .2
            .into_iter()
            .map(|m| m.media_id)
            .collect::<Vec<_>>(),
        vec![resumed.unwrap()]
    );

    // A real editable copy must describe the same Series scope as its rule,
    // and Home must attach that exact collection instead of forking it again.
    use ferrex_core::{
        api::types::collections::{
            CollectionMediaKind, CollectionMediaScope,
            GetCollectionDetailRequest, UpdateCollectionRequest,
        },
        database::{
            repositories::collections::PostgresCollectionRepository,
            repository_ports::collections::{
                CollectionReadMode, CollectionRepository,
            },
        },
        domain::home::collection_row_key,
    };
    let (original_id, original_hash, _) =
        repo.evaluate(&c, "recently_released_series", 40).await?;
    let id = repo
        .copy(&c, "recently_released_series", copy_request(repo.catalog()))
        .await?
        .collection_id
        .unwrap();
    assert_ne!(id, original_id);
    let collections = PostgresCollectionRepository::new(pool.clone());
    let inspect = GetCollectionDetailRequest {
        include_rule: true,
        ..Default::default()
    };
    let copied = collections
        .get_collection_detail(id, inspect.clone(), CollectionReadMode::Normal)
        .await?
        .unwrap();
    assert_eq!(copied.summary.identity.id, id);
    assert_eq!(
        copied.summary.media_scope,
        CollectionMediaScope::Types {
            media_types: vec![CollectionMediaKind::Series]
        }
    );
    let copied_rule = copied.rule.unwrap();
    assert_eq!(
        copied_rule.rule_hash()?,
        repo.catalog()
            .definition("recently_released_series")
            .unwrap()
            .rule(c.account_id())
            .rule_hash()?
    );
    let (revision, mut rows, _) = repo.snapshot(&c).await?;
    rows.push(HomePreference {
        row_key: collection_row_key(id),
        hidden: false,
        pinned: false,
        position: rows.len() as u32,
    });
    let attached = repo
        .attach(
            &c,
            HomeAttachRequest {
                schema_version: 1,
                mutation_id: Uuid::now_v7(),
                expected_revision: revision,
                expected_catalog_revision: repo.catalog().revision().into(),
                collection_id: id,
                rows,
            },
        )
        .await?;
    assert!(attached.source_present);
    let snapshot = repo.collection_snapshot(&c, id, Some(40)).await?.unwrap();
    assert_eq!(snapshot.collection_id, id);
    assert_eq!(snapshot.rule_hash, Some(copied_rule.rule_hash()?));
    assert_eq!(
        snapshot
            .items
            .iter()
            .map(|m| m.media_id)
            .collect::<Vec<_>>(),
        series_ids
    );
    assert_eq!(snapshot.items[0].title, "Series 0");
    assert_eq!(snapshot.items[1].title, "Series 1");

    let mut edited_rule = copied_rule;
    edited_rule.limit.max_items = Some(1);
    collections
        .update_collection(
            id,
            UpdateCollectionRequest {
                title: Some("Edited release collection".into()),
                rule: Some(edited_rule),
                expected_revision: Some(copied.summary.version.revision),
                ..Default::default()
            },
        )
        .await?;
    let edited = repo.collection_snapshot(&c, id, Some(40)).await?.unwrap();
    assert_eq!(edited.collection_id, id);
    assert_eq!(edited.title, "Edited release collection");
    assert_eq!(edited.items.len(), 1);
    assert_eq!(edited.items[0].media_id, series_ids[0]);
    assert!(edited.definition_revision > snapshot.definition_revision);
    assert_eq!(
        repo.catalog().revision_for(&repo.snapshot(&c).await?.1),
        attached.layout.catalog_revision
    );
    // Inspect the original persisted definition before evaluate could reseed it.
    let original = collections
        .get_collection_detail(original_id, inspect, CollectionReadMode::Normal)
        .await?
        .unwrap();
    assert_eq!(original.rule.unwrap().rule_hash()?, original_hash);
    assert_eq!(original.summary.title, "Recently released series");
    assert_eq!(
        repo.evaluate(&c, "recently_released_series", 40)
            .await?
            .2
            .len(),
        2
    );
    Ok(())
}

// These documents model already-retained empty channels. No creation/session
// command is used by Home; the actual channel helper must authorize the owner.
async fn home_channels_empty(
    pool: &PgPool,
    owner: Uuid,
    count: usize,
) -> Result<Vec<Uuid>> {
    use ferrex_core::api::types::channels::*;
    let mut ids = Vec::new();
    for _ in 0..count {
        let id = Uuid::now_v7();
        let definition = PersonalChannelDefinitionV2 {
            id,
            schema_version: PERSONAL_CHANNEL_SCHEMA_VERSION,
            revision: 1,
            title: "PRIVATE RETAINED EMPTY CHANNEL".into(),
            archived: false,
            source_order: SourceOrder::Ordered,
            turn_length: TurnLength::OneItem,
            sources: vec![],
            follow_role: None,
        };
        let session = PersonalChannelSessionV2 {
            id: Uuid::now_v7(),
            channel_id: id,
            schema_version: PERSONAL_CHANNEL_SCHEMA_VERSION,
            revision: 0,
            definition_revision: 1,
            scheduler_revision: 0,
            status: PersonalSessionStatus::Paused,
            round: RoundState {
                round_id: Uuid::now_v7(),
                number: 0,
                source_ids: vec![],
                next_index: 0,
                visited_source_ids: vec![],
            },
            current_turn: None,
            previous_item: None,
            next_item: None,
            item_replay: false,
            item_index: 0,
            position_ms: 0,
            duration_ms: None,
            ticket: None,
            source_states: vec![],
            future: ChannelForecastV2::default(),
        };
        sqlx::query("INSERT INTO channels(id,owner_id,document) VALUES($1,$2,$3)")
            .bind(id).bind(owner).bind(serde_json::json!({"kind":"personal","definition":definition,"session":session})).execute(pool).await?;
        ids.push(id);
    }
    Ok(ids)
}
async fn home_channels_config(
    pool: &PgPool,
    c: &AuthorizedCorpus,
) -> Result<serde_json::Value> {
    Ok(sqlx::query_scalar("SELECT source_config FROM native_home_preferences WHERE server_id=$1 AND account_id=$2")
        .bind(c.server_id()).bind(c.account_id()).fetch_one(pool).await?)
}
async fn home_channels_command(
    repo: &HomeRepository,
    c: &AuthorizedCorpus,
    change: HomeChannelsChangeV1,
) -> Result<HomeLayoutRequestV2> {
    use ferrex_core::domain::home::CHANNELS_ROW;
    let (revision, mut rows, _, catalog_revision, config, _) =
        repo.snapshot_sources(c).await?;
    match &change {
        HomeChannelsChangeV1::Set { .. } if config.is_none() => {
            rows.push(HomePreference {
                row_key: CHANNELS_ROW.into(),
                hidden: true,
                pinned: false,
                position: rows.len() as u32,
            })
        }
        HomeChannelsChangeV1::Remove => {
            rows.retain(|p| p.row_key != CHANNELS_ROW)
        }
        _ => {}
    }
    for (position, row) in rows.iter_mut().enumerate() {
        row.position = position as u32;
    }
    Ok(HomeLayoutRequestV2 {
        schema_version: 2,
        mutation_id: Uuid::now_v7(),
        expected_revision: revision,
        expected_catalog_revision: catalog_revision,
        rows,
        suggestion_action: None,
        channels: change,
    })
}

#[test]
fn home_channels_legacy_bytes_and_unknown_capability_remain_compatible()
-> Result<()> {
    use ferrex_core::application::lab_selection::canonical_hash;
    let raw = serde_json::json!({"schema_version":1,"mutation_id":Uuid::from_u128(1),
        "expected_revision":0,"expected_catalog_revision":"legacy","rows":[]});
    let command: HomeLayoutRequest = serde_json::from_value(raw.clone())?;
    assert_eq!(serde_json::to_value(&command)?, raw);
    assert_eq!(canonical_hash(&command)?, canonical_hash(&raw)?);
    assert!(matches!(
        serde_json::from_value::<HomeLayoutCommand>(raw)?,
        HomeLayoutCommand::Legacy(_)
    ));
    let support: HomeRowSourceSupport = serde_json::from_value(
        serde_json::json!({
            "version":1,"max_rows":33,"max_attached_collections":16,
            "channels":{"version":9,"read_version":2,"layout_version":2,"summary_window_limit":20}
        }),
    )?;
    assert!(support.supports_v1() && support.channels.is_none());
    let future: HomeRowSourceSupport = serde_json::from_value(
        serde_json::json!({
            "version":1,"max_rows":33,"max_attached_collections":16,"channels":{"version":99}
        }),
    )?;
    assert!(
        future.supports_v1() && future.channels.is_none(),
        "unknown future capability must not decode its payload or authorize v2"
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_channels_batches_persist_replay_before_admission_and_keep_v1_isolated(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        application::lab_selection::canonical_hash, domain::home::CHANNELS_ROW,
    };
    let c = account(&pool).await?;
    let other = account(&pool).await?;
    let cat = catalog(false);
    let repo = HomeRepository::new(pool.clone(), cat.clone());
    let (_, prefs) = repo.preferences(&c).await?;
    let legacy = HomeLayoutRequest {
        schema_version: 1,
        mutation_id: Uuid::now_v7(),
        expected_revision: 0,
        expected_catalog_revision: cat.revision().into(),
        rows: prefs.clone(),
        suggestion_action: Some(HomeSuggestionAction::Skip),
    };
    let old = repo.layout(&c, legacy.clone()).await?;
    let mut ids = home_channels_empty(&pool, c.account_id(), 25).await?;
    ids.reverse();
    let channels_before: serde_json::Value = sqlx::query_scalar(
        "SELECT jsonb_agg(to_jsonb(c) ORDER BY id) FROM channels c",
    )
    .fetch_one(&pool)
    .await?;
    let command = home_channels_command(
        &repo,
        &c,
        HomeChannelsChangeV1::Set {
            channel_ids: ids.clone(),
        },
    )
    .await?;
    let first = repo.layout_sources(&c, command.clone()).await?;
    assert_eq!(first.schema_version, 2);
    let saved = home_channels_config(&pool, &c).await?;
    assert_eq!(saved["channels"]["channel_ids"], serde_json::json!(ids));
    let restarted = HomeRepository::new(pool.clone(), cat.clone());
    let snapshot = restarted.snapshot_sources(&c).await?;
    assert_eq!(
        snapshot.4.unwrap().channel_ids,
        ids,
        "25 empty channels exceed one helper batch and remain ordered"
    );
    assert!(snapshot.1.iter().any(|p| p.row_key == CHANNELS_ROW));
    let copied = repo
        .copy(
            &c,
            "fixture_movies",
            HomeCopyRequest {
                schema_version: 1,
                request_id: Uuid::now_v7(),
                expected_catalog_revision: snapshot.3,
                title: "Copy from the current source-aware catalog".into(),
            },
        )
        .await?;
    assert_eq!(copied.outcome, HomeCopyOutcome::Created);

    assert!(
        !repo
            .preferences(&c)
            .await?
            .1
            .iter()
            .any(|p| p.row_key == CHANNELS_ROW)
    );
    assert!(repo.snapshot_sources(&other).await?.4.is_none());
    let replay = repo.layout(&c, legacy.clone()).await?;
    assert!(replay.replayed);
    assert_eq!(replay.receipt.revision, old.receipt.revision);
    assert!(!replay.rows.iter().any(|p| p.row_key == CHANNELS_ROW));
    let persisted_hash: String = sqlx::query_scalar("SELECT payload_hash FROM native_home_layout_mutations WHERE server_id=$1 AND account_id=$2 AND mutation_id=$3")
        .bind(c.server_id()).bind(c.account_id()).bind(legacy.mutation_id).fetch_one(&pool).await?;
    assert_eq!(persisted_hash, canonical_hash(&legacy)?);
    let mut fresh_legacy = legacy;
    fresh_legacy.mutation_id = Uuid::now_v7();
    assert!(matches!(
        repo.layout(&c, fresh_legacy).await,
        Err(HomeError::Conflict("home_source_version_required"))
    ));
    // A later lost channel and stale CAS cannot invalidate original accepted replay.
    sqlx::query("UPDATE channels SET owner_id=$2 WHERE id=$1")
        .bind(ids[0])
        .bind(other.account_id())
        .execute(&pool)
        .await?;
    let replay = repo.layout_sources(&c, command.clone()).await?;
    assert!(
        replay.replayed && replay.receipt.revision == first.receipt.revision
    );
    let mut changed = command.clone();
    changed.channels = HomeChannelsChangeV1::Set {
        channel_ids: vec![ids[1]],
    };
    assert!(matches!(
        repo.layout_sources(&c, changed).await,
        Err(HomeError::Conflict("home_mutation_conflict"))
    ));
    let mut a =
        home_channels_command(&repo, &c, HomeChannelsChangeV1::Keep).await?;
    a.rows
        .iter_mut()
        .find(|p| p.row_key == CHANNELS_ROW)
        .unwrap()
        .pinned = true;
    let mut b = a.clone();
    b.mutation_id = Uuid::now_v7();
    let (a, b) =
        tokio::join!(repo.layout_sources(&c, a), repo.layout_sources(&c, b));
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
    assert_eq!(home_channels_config(&pool, &c).await?, saved);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM channel_modes")
            .fetch_one(&pool)
            .await?,
        0
    );
    let mut channels_after: serde_json::Value = sqlx::query_scalar(
        "SELECT jsonb_agg(to_jsonb(c) ORDER BY id) FROM channels c",
    )
    .fetch_one(&pool)
    .await?;
    // Only the deliberate fixture revocation above changed a channel document.
    let before = channels_before.as_array().unwrap();
    for row in channels_after.as_array_mut().unwrap() {
        let original = before.iter().find(|r| r["id"] == row["id"]).unwrap();
        if row["id"] == serde_json::json!(ids[0]) {
            row["owner_id"] = serde_json::json!(c.account_id());
        }
        assert_eq!(row, original);
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_channels_unavailable_selection_survives_keep_skip_and_explicit_edits(
    pool: PgPool,
) -> Result<()> {
    let c = account(&pool).await?;
    let foreign = account(&pool).await?;
    let ids = home_channels_empty(&pool, c.account_id(), 3).await?;
    let denied = home_channels_empty(&pool, foreign.account_id(), 1).await?[0];
    let repo = HomeRepository::new(pool.clone(), catalog(false));
    let command = home_channels_command(
        &repo,
        &c,
        HomeChannelsChangeV1::Set {
            channel_ids: ids[..2].to_vec(),
        },
    )
    .await?;
    repo.layout_sources(&c, command.clone()).await?;
    sqlx::query("UPDATE channels SET owner_id=$2 WHERE id=$1")
        .bind(ids[1])
        .bind(foreign.account_id())
        .execute(&pool)
        .await?;
    let saved = home_channels_config(&pool, &c).await?;
    let read = repo.snapshot_sources(&c).await?;
    assert_eq!(read.4.unwrap().channel_ids, vec![ids[0]]);
    assert_eq!(
        home_channels_config(&pool, &c).await?,
        saved,
        "read filtering must not prune saved selection"
    );
    let mut keep =
        home_channels_command(&repo, &c, HomeChannelsChangeV1::Keep).await?;
    keep.suggestion_action = Some(HomeSuggestionAction::Skip);
    repo.layout_sources(&c, keep).await?;
    assert_eq!(home_channels_config(&pool, &c).await?, saved);
    let set = home_channels_command(
        &repo,
        &c,
        HomeChannelsChangeV1::Set {
            channel_ids: vec![ids[1], ids[0], ids[2]],
        },
    )
    .await?;
    repo.layout_sources(&c, set).await?; // Retained unavailable ID is not re-admitted.
    let before = home_channels_config(&pool, &c).await?;
    let rejected = home_channels_command(
        &repo,
        &c,
        HomeChannelsChangeV1::Set {
            channel_ids: vec![ids[0], denied],
        },
    )
    .await?;
    assert!(matches!(
        repo.layout_sources(&c, rejected).await,
        Err(HomeError::NotFound)
    ));
    assert_eq!(home_channels_config(&pool, &c).await?, before);
    let mut malformed = home_channels_command(
        &repo,
        &c,
        HomeChannelsChangeV1::Set {
            channel_ids: vec![ids[0], ids[0]],
        },
    )
    .await?;
    assert!(repo.layout_sources(&c, malformed.clone()).await.is_err());
    malformed.channels = HomeChannelsChangeV1::Set {
        channel_ids: vec![Uuid::nil()],
    };
    assert!(repo.layout_sources(&c, malformed).await.is_err());
    let state: serde_json::Value = sqlx::query_scalar(
        "SELECT jsonb_agg(to_jsonb(c) ORDER BY id) FROM channels c",
    )
    .fetch_one(&pool)
    .await?;
    let remove =
        home_channels_command(&repo, &c, HomeChannelsChangeV1::Remove).await?;
    repo.layout_sources(&c, remove).await?;
    assert_eq!(
        home_channels_config(&pool, &c).await?,
        serde_json::json!({})
    );
    assert_eq!(
        sqlx::query_scalar::<_, serde_json::Value>(
            "SELECT jsonb_agg(to_jsonb(c) ORDER BY id) FROM channels c"
        )
        .fetch_one(&pool)
        .await?,
        state
    );
    Ok(())
}

#[test]
fn home_management_projection_states_and_unknown_layout_metadata_are_tolerant()
-> Result<()> {
    use serde_json::json;
    let state = HomeChannelsConfigStateV1::NotConfigured;
    assert_eq!(
        serde_json::to_value(&state)?,
        json!({"state":"not_configured"})
    );
    let empty = HomeChannelsConfigStateV1::Configured {
        config: HomeChannelsConfigV1 {
            version: 1,
            channel_ids: vec![],
        },
    };
    assert_eq!(
        serde_json::to_value(&empty)?,
        json!({"state":"configured","config":{"version":1,"channel_ids":[]}})
    );
    let legacy = HomeLayoutResponse {
        schema_version: 1,
        layout_revision: 2,
        catalog_revision: "current".into(),
        rows: vec![],
        receipt: HomeLayoutReceipt {
            mutation_id: Uuid::new_v4(),
            revision: 1,
            catalog_revision: "original".into(),
        },
        replayed: true,
        suggestion_enrollment: None,
        channels_config_v1: None,
    };
    let raw = serde_json::to_value(&legacy)?;
    assert!(raw.get("channels_config_v1").is_none());
    let id = Uuid::new_v4();
    for projection in [
        json!({"state":"future","title":"STALE_LABEL"}),
        json!({"state":"configured","config":{"version":2,"channel_ids":[id]}}),
        json!({"state":"configured","config":{"version":1,"channel_ids":[id,id]}}),
        json!({"state":"configured","config":{"version":1,"channel_ids":[Uuid::nil()]}}),
        json!({"state":"configured","config":{"version":1,"channel_ids":"invalid"}}),
        json!({"state":"not_configured","config":{"version":1,"channel_ids":[id]}}),
    ] {
        let mut future = raw.clone();
        future["channels_config_v1"] = projection;
        let decoded: HomeLayoutResponse = serde_json::from_value(future)?;
        assert_eq!(
            decoded.channels_config_v1,
            Some(HomeChannelsConfigStateV1::Unsupported)
        );
        assert!(!serde_json::to_string(&decoded)?.contains("STALE_LABEL"));
        assert!(!decoded.channels_config_v1.as_ref().unwrap().is_supported());
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_management_projection_is_complete_scoped_and_current_beside_original_receipt(
    pool: PgPool,
) -> Result<()> {
    let c = account(&pool).await?;
    let other = account(&pool).await?;
    let repo = HomeRepository::new(pool.clone(), catalog(false));
    let (revision, rows) = repo.preferences(&c).await?;
    let legacy = HomeLayoutRequest {
        schema_version: 1,
        mutation_id: Uuid::now_v7(),
        expected_revision: revision,
        expected_catalog_revision: repo.catalog().revision().into(),
        rows,
        suggestion_action: Some(HomeSuggestionAction::Skip),
    };
    let legacy_result = repo.layout(&c, legacy.clone()).await?;
    assert!(legacy_result.channels_config_v1.is_none());
    assert!(
        serde_json::to_value(&legacy_result)?
            .get("channels_config_v1")
            .is_none()
    );
    assert_eq!(
        repo.snapshot_sources_with_management(&c).await?.6,
        HomeChannelsConfigStateV1::NotConfigured
    );
    let ids = home_channels_empty(&pool, c.account_id(), 3).await?;
    let original = home_channels_command(
        &repo,
        &c,
        HomeChannelsChangeV1::Set {
            channel_ids: ids[..2].to_vec(),
        },
    )
    .await?;
    let first = repo.layout_sources(&c, original.clone()).await?;
    let expected = HomeChannelsConfigStateV1::Configured {
        config: HomeChannelsConfigV1 {
            version: 1,
            channel_ids: ids[..2].to_vec(),
        },
    };
    assert_eq!(first.channels_config_v1, Some(expected.clone()));
    sqlx::query("UPDATE channels SET owner_id=$2 WHERE id=$1")
        .bind(ids[1])
        .bind(other.account_id())
        .execute(&pool)
        .await?;
    let snapshot = repo.snapshot_sources_with_management(&c).await?;
    assert_eq!(snapshot.4.unwrap().channel_ids, vec![ids[0]]);
    assert_eq!(
        snapshot.6, expected,
        "management retains complete opaque saved references"
    );
    assert_eq!(
        repo.snapshot_sources_with_management(&other).await?.6,
        HomeChannelsConfigStateV1::NotConfigured
    );
    assert!(!serde_json::to_string(&snapshot.6)?.contains("PRIVATE"));
    let new_order = vec![ids[2], ids[1], ids[0]];
    let changed = home_channels_command(
        &repo,
        &c,
        HomeChannelsChangeV1::Set {
            channel_ids: new_order.clone(),
        },
    )
    .await?;
    let latest = repo.layout_sources(&c, changed).await?;
    let replay = repo.layout_sources(&c, original.clone()).await?;
    assert!(replay.replayed);
    assert_eq!(replay.layout_revision, latest.layout_revision);
    assert_eq!(replay.receipt.revision, first.receipt.revision);
    assert_ne!(replay.layout_revision, replay.receipt.revision);
    assert_eq!(
        replay.channels_config_v1,
        Some(HomeChannelsConfigStateV1::Configured {
            config: HomeChannelsConfigV1 {
                version: 1,
                channel_ids: new_order
            }
        })
    );
    let before = home_channels_config(&pool, &c).await?;
    let keep =
        home_channels_command(&repo, &c, HomeChannelsChangeV1::Keep).await?;
    let kept = repo.layout_sources(&c, keep).await?;
    assert_eq!(kept.channels_config_v1, replay.channels_config_v1);
    assert_eq!(home_channels_config(&pool, &c).await?, before);
    let old_replay = repo.layout(&c, legacy).await?;
    assert!(old_replay.replayed && old_replay.channels_config_v1.is_none());
    let empty = home_channels_command(
        &repo,
        &c,
        HomeChannelsChangeV1::Set {
            channel_ids: vec![],
        },
    )
    .await?;
    let empty = repo.layout_sources(&c, empty).await?;
    assert_eq!(
        empty.channels_config_v1,
        Some(HomeChannelsConfigStateV1::Configured {
            config: HomeChannelsConfigV1 {
                version: 1,
                channel_ids: vec![]
            }
        })
    );
    let remove =
        home_channels_command(&repo, &c, HomeChannelsChangeV1::Remove).await?;
    let removed = repo.layout_sources(&c, remove).await?;
    assert_eq!(
        removed.channels_config_v1,
        Some(HomeChannelsConfigStateV1::NotConfigured)
    );
    let replay = repo.layout_sources(&c, original).await?;
    assert!(replay.replayed);
    assert_eq!(
        replay.channels_config_v1,
        Some(HomeChannelsConfigStateV1::NotConfigured)
    );
    assert_eq!(replay.layout_revision, removed.layout_revision);
    assert_eq!(replay.receipt.revision, first.receipt.revision);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM channel_modes")
            .fetch_one(&pool)
            .await?,
        0
    );
    Ok(())
}

/// Committed values of the Home system rows that reads must keep repaired,
/// plus each row's xmin (unchanged xmin means no tuple was rewritten).
async fn system_rows(
    pool: &PgPool,
    id: Uuid,
) -> Result<(serde_json::Value, Vec<String>)> {
    let state: serde_json::Value = sqlx::query_scalar(
        r#"SELECT jsonb_build_object(
            'definition', (SELECT to_jsonb(d) - 'updated_at' FROM collection_definitions d WHERE d.id=$1),
            'rule', (SELECT to_jsonb(r) - 'updated_at' FROM collection_dynamic_rules r WHERE r.collection_id=$1),
            'placements', (SELECT jsonb_agg(to_jsonb(p) - 'updated_at' - 'id' - 'created_at' - 'pinned_at' || jsonb_build_object('pinned_at_set', p.pinned_at IS NOT NULL) ORDER BY p.shelf_key) FROM collection_shelf_placements p WHERE p.collection_id=$1),
            'materializations', (SELECT jsonb_agg(jsonb_build_object('rule_hash', m.rule_hash, 'state', m.state) ORDER BY m.id) FROM collection_materializations m WHERE m.collection_id=$1)
        )"#,
    )
    .bind(id)
    .fetch_one(pool)
    .await?;
    let xmins: Vec<String> = sqlx::query_scalar(
        "SELECT xmin::text FROM collection_definitions WHERE id=$1 UNION ALL SELECT xmin::text FROM collection_dynamic_rules WHERE collection_id=$1 UNION ALL (SELECT xmin::text FROM collection_shelf_placements WHERE collection_id=$1 ORDER BY id)",
    )
    .bind(id)
    .fetch_all(pool)
    .await?;
    Ok((state, xmins))
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn warm_reads_skip_current_system_rows_and_repair_any_drift(
    pool: PgPool,
) -> Result<()> {
    let c = account(&pool).await?;
    let lib = library(&pool).await?;
    let visible = movie(&pool, lib, "Visible", 91, 0).await?;
    let c = restrict(&pool, &c, vec![lib]).await?;
    let repo = HomeRepository::new(pool.clone(), catalog(true));
    let keys = ["fixture_movies", "fixture_series"];
    let (repo_ref, c_ref) = (&repo, &c);
    let read = move || async move {
        let mut rows = repo_ref.evaluate_many(c_ref, &keys, 20).await?;
        let (id, _, members) = rows.remove("fixture_movies").unwrap();
        assert_eq!(
            members.iter().map(|m| m.media_id).collect::<Vec<_>>(),
            vec![visible]
        );
        Ok::<_, anyhow::Error>(id.0)
    };
    let id = read().await?;
    let (canonical, seeded) = system_rows(&pool, id).await?;
    assert_eq!(seeded.len(), 3, "{canonical:#}");
    // Warm reads write nothing: no definition, rule or placement tuple changes.
    for _ in 0..2 {
        assert_eq!(read().await?, id);
        assert_eq!(
            system_rows(&pool, id).await?,
            (canonical.clone(), seeded.clone())
        );
    }
    let other = repo.evaluate(&c, "fixture_series", 20).await?.0.0;
    let other_rows = system_rows(&pool, other).await?;
    assert_eq!(repo.evaluate(&c, "fixture_series", 20).await?.0.0, other);
    assert_eq!(system_rows(&pool, other).await?, other_rows);

    for drift in [
        "UPDATE collection_shelf_placements SET hidden_at=now() WHERE collection_id=$1",
        "UPDATE collection_definitions SET archived_at=now() WHERE id=$1",
        "UPDATE collection_definitions SET deleted_at=now() WHERE id=$1",
        "UPDATE collection_definitions SET title='Drifted', description=NULL WHERE id=$1",
        r#"UPDATE collection_definitions SET artwork='{"presentation":{"kind":"drifted"}}' WHERE id=$1"#,
        "UPDATE collection_definitions SET owner_display_name='Someone' WHERE id=$1",
        "UPDATE collection_dynamic_rules SET enabled=false WHERE collection_id=$1",
        "UPDATE collection_dynamic_rules SET last_validation_error='drifted' WHERE collection_id=$1",
        "UPDATE collection_shelf_placements SET pinned=NOT pinned, pinned_at=CASE WHEN pinned THEN NULL ELSE now() END WHERE collection_id=$1",
        "UPDATE collection_shelf_placements SET position=position+7, position_key=position_key+7 WHERE collection_id=$1",
        "UPDATE collection_shelf_placements SET metadata='{}'::jsonb WHERE collection_id=$1",
        "DELETE FROM collection_shelf_placements WHERE collection_id=$1",
        "DELETE FROM collection_dynamic_rules WHERE collection_id=$1",
    ] {
        sqlx::query(drift).bind(id).execute(&pool).await?;
        assert_ne!(system_rows(&pool, id).await?.0, canonical, "{drift}");
        assert_eq!(read().await?, id, "{drift}");
        let (repaired, _) = system_rows(&pool, id).await?;
        let strip = |mut v: serde_json::Value| {
            // A recreated placement or rule gets a fresh created_at/id.
            if let Some(rule) = v["rule"].as_object_mut() {
                rule.remove("created_at");
            }
            v
        };
        assert_eq!(strip(repaired), strip(canonical.clone()), "{drift}");
    }

    // A changed rule is restored and its other-hash materializations go stale.
    sqlx::query(r#"UPDATE collection_dynamic_rules SET rule_json=rule_json||'{"drifted":true}', rule_hash='drifted' WHERE collection_id=$1"#)
        .bind(id).execute(&pool).await?;
    sqlx::query("INSERT INTO collection_materializations(collection_id,rule_hash,state,evaluated_at) VALUES($1,'drifted','ready',now())")
        .bind(id).execute(&pool).await?;
    read().await?;
    let (repaired, _) = system_rows(&pool, id).await?;
    assert_eq!(
        repaired["rule"]["rule_hash"],
        canonical["rule"]["rule_hash"]
    );
    assert_eq!(
        repaired["rule"]["rule_json"],
        canonical["rule"]["rule_json"]
    );
    assert_eq!(
        repaired["materializations"],
        serde_json::json!([{"rule_hash": "drifted", "state": "stale"}])
    );
    // Current again: further reads leave every tuple alone.
    let settled = system_rows(&pool, id).await?;
    read().await?;
    assert_eq!(system_rows(&pool, id).await?, settled);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_card_fields_match_full_media_reference_per_member(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        database::{
            repositories::{
                home::HomeMediaFields,
                media_references::PostgresMediaReferencesRepository,
            },
            repository_ports::media_references::MediaReferencesRepository,
        },
        types::{EpisodeID, Media, SeasonID, SeriesID},
    };
    use serde_json::json;
    let lib = library(&pool).await?;
    let shows = LibraryId(Uuid::now_v7());
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'tvshows',ARRAY[$2])").bind(shows.0).bind(shows.0.to_string()).execute(&pool).await?;
    let image = |kind: &'static str, media: Uuid| {
        let pool = pool.clone();
        async move {
            let id = Uuid::now_v7();
            sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'poster',$2,$3,$4::media_type,600,900,0,0)")
                .bind(id).bind(format!("/{id}.jpg")).bind(media).bind(kind).execute(&pool).await?;
            Ok::<_, anyhow::Error>(id)
        }
    };
    let snapshot = |kind: &'static str,
                    media: Uuid,
                    extra: serde_json::Value| {
        let pool = pool.clone();
        async move {
            let mut payload = json!({"id":1,"title":"Snapshot title","name":"Snapshot name","images":{"posters":[],"backdrops":[],"logos":[],"stills":[]},"cast":[],"crew":[],"external_ids":{}});
            payload
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES($1,$2,1,$3,now())")
                .bind(kind).bind(media).bind(payload).execute(&pool).await?;
            Ok::<_, anyhow::Error>(())
        }
    };
    let movie_metadata = |movie: Uuid, poster: Uuid| {
        let pool = pool.clone();
        async move {
            sqlx::query("INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,release_date,runtime,vote_average,primary_poster_image_id,primary_backdrop_image_id) VALUES($1,$2,1,1,'Normalized','1999-03-31',136,8.7,$3,$3)")
                .bind(movie).bind(lib.0).bind(poster).execute(&pool).await?;
            Ok::<_, anyhow::Error>(())
        }
    };
    let series = |title: &'static str, tmdb: i64| {
        let pool = pool.clone();
        async move {
            let id = Uuid::now_v7();
            sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,$3,$4)").bind(id).bind(shows.0).bind(tmdb).bind(title).execute(&pool).await?;
            Ok::<_, anyhow::Error>(id)
        }
    };

    // Snapshot with a null poster while normalized metadata has one: null wins.
    let null_poster = movie(&pool, lib, "Null poster", 1, 0).await?;
    let p = image("movie", *null_poster.as_uuid()).await?;
    movie_metadata(*null_poster.as_uuid(), p).await?;
    snapshot("movie", *null_poster.as_uuid(), json!({"primary_poster_iid":null,"primary_backdrop_iid":p,"release_date":"2020-02-02","runtime":101})).await?;
    // No snapshot: every field comes from normalized columns.
    let normalized = movie(&pool, lib, "Normalized movie", 2, 0).await?;
    let p = image("movie", *normalized.as_uuid()).await?;
    movie_metadata(*normalized.as_uuid(), p).await?;
    // A non-date release string and a vote that is not exact in f32.
    let odd = movie(&pool, lib, "Odd values", 3, 0).await?;
    snapshot(
        "movie",
        *odd.as_uuid(),
        json!({"release_date":"not-a-date","vote_average":7.123,"runtime":0}),
    )
    .await?;
    // Unavailable file, and no snapshot plus no metadata: both NotFound.
    let unavailable = movie(&pool, lib, "Unavailable", 4, 0).await?;
    snapshot("movie", *unavailable.as_uuid(), json!({})).await?;
    sqlx::query("UPDATE media_files SET is_available=false WHERE media_id=$1")
        .bind(*unavailable.as_uuid())
        .execute(&pool)
        .await?;
    let bare = movie(&pool, lib, "Bare", 5, 0).await?;
    // A snapshot invalid in a field Home reads fails on both paths.
    let bad_runtime = movie(&pool, lib, "Bad runtime", 6, 0).await?;
    snapshot("movie", *bad_runtime.as_uuid(), json!({"runtime":"long"}))
        .await?;
    // An empty stored title fails both paths as Internal, even with a snapshot.
    let empty_title = movie(&pool, lib, "", 9, 0).await?;
    snapshot(
        "movie",
        *empty_title.as_uuid(),
        json!({"release_date":"2020-02-02","runtime":101}),
    )
    .await?;
    let series_normalized = series("Normalized series", 71).await?;
    let p = image("series", series_normalized).await?;
    sqlx::query("INSERT INTO series_metadata(series_id,tmdb_id,name,first_air_date,vote_average,primary_poster_image_id) VALUES($1,7,'Ignored name','2008-01-20',9.5,$2)").bind(series_normalized).bind(p).execute(&pool).await?;
    let series_snapshot = series("Snapshot series", 72).await?;
    snapshot("series", series_snapshot, json!({"first_air_date":"2011-04-17","vote_average":8.4,"runtime":55,"release_date":"ignored"})).await?;
    let series_bare = series("Bare series", 73).await?;
    // TMDB has no poster for these, which is no reason to miss the rest.
    let no_poster = movie(&pool, lib, "No poster", 10, 0).await?;
    sqlx::query("INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,release_date) VALUES($1,$2,1,10,'Normalized','1961-03-03')").bind(*no_poster.as_uuid()).bind(lib.0).execute(&pool).await?;
    let series_no_poster = series("Series without poster", 74).await?;
    sqlx::query("INSERT INTO series_metadata(series_id,tmdb_id,name,first_air_date) VALUES($1,74,'Ignored name','1974-05-05')").bind(series_no_poster).execute(&pool).await?;
    let series_no_poster = MediaID::Series(SeriesID(series_no_poster));
    let members = [
        no_poster,
        series_no_poster,
        null_poster,
        normalized,
        odd,
        unavailable,
        bare,
        bad_runtime,
        empty_title,
        MediaID::Series(SeriesID(series_normalized)),
        MediaID::Series(SeriesID(series_snapshot)),
        MediaID::Series(SeriesID(series_bare)),
        MediaID::Season(SeasonID(Uuid::now_v7())),
        MediaID::Episode(EpisodeID(Uuid::now_v7())),
    ];
    let cards = HomeRepository::new(pool.clone(), catalog(false))
        .media_card_fields(&members)
        .await?;
    // Season and Episode members stay on the full reference read.
    assert_eq!(cards.len(), 12);
    let full = PostgresMediaReferencesRepository::new(pool.clone());
    for member in &members[..12] {
        let card = &cards[member];
        match (full.get_media_reference(member).await, card) {
            (Ok(Media::Movie(m)), Ok(card)) => assert_eq!(
                *card,
                HomeMediaFields {
                    title: m.title.to_string(),
                    poster_iid: m.details.primary_poster_iid,
                    backdrop_iid: m.details.primary_backdrop_iid,
                    release_date: m.details.release_date,
                    runtime_minutes: m.details.runtime,
                    vote_average: m.details.vote_average,
                    library_id: m.library_id,
                },
                "{member:?}"
            ),
            (Ok(Media::Series(s)), Ok(card)) => assert_eq!(
                *card,
                HomeMediaFields {
                    title: s.title.to_string(),
                    poster_iid: s.details.primary_poster_iid,
                    backdrop_iid: s.details.primary_backdrop_iid,
                    release_date: s.details.first_air_date,
                    runtime_minutes: None,
                    vote_average: s.details.vote_average,
                    library_id: s.library_id,
                },
                "{member:?}"
            ),
            (Err(_), Err(_)) => {}
            (full, card) => {
                panic!("{member:?}: full ok={} vs {card:?}", full.is_ok())
            }
        }
    }
    let ok = |id: &MediaID| cards[id].as_ref().unwrap().clone();
    for (id, date) in
        [(no_poster, "1961-03-03"), (series_no_poster, "1974-05-05")]
    {
        let card = ok(&id);
        assert_eq!(card.poster_iid, None);
        assert_eq!(card.release_date.as_deref(), Some(date));
    }
    assert_eq!(ok(&null_poster).poster_iid, None);
    assert!(ok(&null_poster).backdrop_iid.is_some());
    assert_eq!(ok(&normalized).release_date.as_deref(), Some("1999-03-31"));
    assert_eq!(ok(&normalized).runtime_minutes, Some(136));
    assert_eq!(ok(&odd).release_date.as_deref(), Some("not-a-date"));
    assert_eq!(ok(&odd).vote_average, Some(7.123_f32));
    assert_eq!(ok(&odd).runtime_minutes, Some(0));
    for missing in [unavailable, bare, MediaID::Series(SeriesID(series_bare))] {
        assert!(
            matches!(
                cards[&missing],
                Err(ferrex_core::error::MediaError::NotFound(_))
            ),
            "{missing:?}"
        );
    }
    assert!(cards[&bad_runtime].is_err());
    let empty_title_error = |error: &ferrex_core::error::MediaError| {
        matches!(
            error,
            ferrex_core::error::MediaError::Internal(message)
                if message.contains("Invalid stored movie title")
        )
    };
    let old = full.get_media_reference(&empty_title).await.err();
    assert!(old.as_ref().is_some_and(empty_title_error), "{old:?}");
    let card = cards[&empty_title].as_ref().err();
    assert!(card.is_some_and(empty_title_error), "{card:?}");
    let s = ok(&MediaID::Series(SeriesID(series_normalized)));
    assert_eq!(
        (s.title.as_str(), s.release_date.as_deref(), s.library_id),
        ("Normalized series", Some("2008-01-20"), shows)
    );

    // Named delta: a snapshot invalid only in fields Home never reads (here a
    // missing required `cast`) fails the full read but not the card.
    let partial = movie(&pool, lib, "Partial snapshot", 8, 0).await?;
    sqlx::query(r#"INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('movie',$1,8,'{"release_date":"2001-01-01"}',now())"#).bind(*partial.as_uuid()).execute(&pool).await?;
    assert!(full.get_media_reference(&partial).await.is_err());
    let cards = HomeRepository::new(pool.clone(), catalog(false))
        .media_card_fields(&[partial])
        .await?;
    assert_eq!(
        cards[&partial].as_ref().unwrap().release_date.as_deref(),
        Some("2001-01-01")
    );
    Ok(())
}
