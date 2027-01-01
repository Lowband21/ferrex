//! Postgres-backed collection repository behavior tests.

use anyhow::Result;
use ferrex_core::api::types::collections::{
    ArchiveCollectionRequest, CollectionDuplicatePolicy, CollectionId,
    CollectionKind, CollectionLimitPolicy, CollectionManualAddItem,
    CollectionManualAddStatus, CollectionMaterializationState,
    CollectionMediaKind, CollectionMediaScope,
    CollectionMemberAvailabilityStatus, CollectionMemberKey, CollectionOwner,
    CollectionPersonRole, CollectionPersonRuleValue,
    CollectionPresentationMode, CollectionRuleField, CollectionRuleOperator,
    CollectionRulePredicate, CollectionRuleValue, CollectionScope,
    CollectionSortDirection, CollectionSortField, CollectionSortKey,
    CollectionSortNulls, CollectionSortPolicy, CollectionSource,
    CollectionVisibility, CollectionWatchStatus,
    CollectionWatchStatusRuleValue, CreateCollectionRequest,
    DynamicCollectionRule, GetCollectionDetailRequest,
    ListCollectionItemsRequest, ListCollectionsRequest,
    ManualAddCollectionItemsRequest, ManualRemoveCollectionItemsRequest,
    PreviewCollectionRuleRequest, RefreshCollectionRuleRequest,
    UpdateCollectionRequest,
};
use ferrex_core::api::types::{
    MarkSystemCollectionsStaleRequest, SystemDiscoveryShelf,
    system_global_explore_collections,
};
use ferrex_core::database::repositories::collections::PostgresCollectionRepository;
use ferrex_core::database::repository_ports::collections::{
    CollectionItemIdentity, CollectionReadMode, CollectionRepository,
};
use ferrex_core::error::MediaError;
use ferrex_core::types::{
    EpisodeID, LibraryId, MediaID, MovieID, SeasonID, SeriesID,
};
use sqlx::PgPool;
use uuid::Uuid;

fn uuid(value: &str) -> Uuid {
    Uuid::parse_str(value).expect("valid uuid")
}

fn movie_library_id() -> LibraryId {
    LibraryId(uuid("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"))
}

fn tv_library_id() -> LibraryId {
    LibraryId(uuid("cccccccc-cccc-cccc-cccc-cccccccccccc"))
}

fn create_request(title: &str) -> CreateCollectionRequest {
    CreateCollectionRequest {
        title: title.to_string(),
        description: None,
        kind: Default::default(),
        source: CollectionSource::Manual,
        owner: CollectionOwner::default(),
        scope: CollectionScope::User,
        visibility: CollectionVisibility::Private,
        presentation: CollectionPresentationMode::Shelf,
        media_scope: CollectionMediaScope::All,
        duplicate_policy: CollectionDuplicatePolicy::DeduplicateMedia,
        artwork: Default::default(),
        theme: Default::default(),
        provenance: None,
        rule: None,
    }
}

fn manual_add_request(
    items: &[(MediaID, Option<u32>)],
    expected_revision: Option<u64>,
    duplicate_policy: Option<CollectionDuplicatePolicy>,
) -> ManualAddCollectionItemsRequest {
    ManualAddCollectionItemsRequest {
        items: items
            .iter()
            .map(|&(media_id, position)| CollectionManualAddItem {
                media_id,
                title_override: None,
                position,
            })
            .collect(),
        expected_revision,
        duplicate_policy,
    }
}

async fn manual_members_and_revision(
    pool: &PgPool,
    id: CollectionId,
) -> Result<(Vec<(Uuid, i64)>, i64)> {
    let members = sqlx::query_as::<_, (Uuid, i64)>(
        "SELECT media_id, position_key::bigint FROM collection_manual_memberships WHERE collection_id = $1 ORDER BY position_key, media_id",
    )
    .bind(id.to_uuid())
    .fetch_all(pool)
    .await?;
    let revision = sqlx::query_scalar::<_, i64>(
        "SELECT revision FROM collection_definitions WHERE id = $1",
    )
    .bind(id.to_uuid())
    .fetch_one(pool)
    .await?;
    Ok((members, revision))
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn manual_add_atomic_rollback_on_late_conflict(
    pool: PgPool,
) -> Result<()> {
    let repo = PostgresCollectionRepository::new(pool.clone());
    let first = Uuid::now_v7();
    let second = Uuid::now_v7();
    seed_movie(&pool, first, Uuid::now_v7(), "First", true).await?;
    seed_movie(&pool, second, Uuid::now_v7(), "Second", true).await?;

    for duplicate in [true, false] {
        let collection = repo
            .create_collection(create_request("Atomic batch"))
            .await?;
        let id = collection.summary.identity.id;
        let items = if duplicate {
            vec![
                (MediaID::Movie(MovieID(first)), None),
                (MediaID::Movie(MovieID(first)), None),
            ]
        } else {
            vec![
                (MediaID::Movie(MovieID(first)), Some(1)),
                (MediaID::Movie(MovieID(second)), Some(1)),
            ]
        };
        let error = repo
            .manual_add_collection_items(
                id,
                manual_add_request(
                    &items,
                    Some(0),
                    Some(CollectionDuplicatePolicy::RejectDuplicates),
                ),
                None,
            )
            .await
            .expect_err("the second item must conflict after the first insert");
        assert!(matches!(error, MediaError::Conflict(_)));
        assert_eq!(manual_members_and_revision(&pool, id).await?, (vec![], 0));
        let detail = repo
            .get_collection_detail(
                id,
                GetCollectionDetailRequest::default(),
                CollectionReadMode::Admin,
            )
            .await?
            .expect("collection remains");
        assert_eq!(detail.summary.version, collection.summary.version);
    }
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn manual_add_atomic_stale_and_noop_outcomes(pool: PgPool) -> Result<()> {
    let repo = PostgresCollectionRepository::new(pool.clone());
    let first = Uuid::now_v7();
    let second = Uuid::now_v7();
    seed_movie(&pool, first, Uuid::now_v7(), "First", true).await?;
    seed_movie(&pool, second, Uuid::now_v7(), "Second", true).await?;
    let collection = repo
        .create_collection(create_request("Revision outcomes"))
        .await?;
    let id = collection.summary.identity.id;
    let first_item = (MediaID::Movie(MovieID(first)), None);
    let second_item = (MediaID::Movie(MovieID(second)), None);
    let added = repo
        .manual_add_collection_items(
            id,
            manual_add_request(&[first_item], Some(0), None),
            None,
        )
        .await?;
    assert_eq!(added.results[0].status, CollectionManualAddStatus::Added);
    assert_eq!(added.version.revision, 1);
    let stale = repo
        .manual_add_collection_items(
            id,
            manual_add_request(&[second_item], Some(0), None),
            None,
        )
        .await
        .expect_err("stale writer must not insert its item");
    assert!(matches!(stale, MediaError::Conflict(_)));
    assert_eq!(
        manual_members_and_revision(&pool, id).await?,
        (vec![(first, 1)], 1)
    );

    for (policy, status) in [
        (
            CollectionDuplicatePolicy::KeepAll,
            CollectionManualAddStatus::AlreadyPresent,
        ),
        (
            CollectionDuplicatePolicy::DeduplicateMedia,
            CollectionManualAddStatus::DuplicateSkipped,
        ),
    ] {
        let duplicate = repo
            .manual_add_collection_items(
                id,
                manual_add_request(&[first_item], Some(1), Some(policy)),
                None,
            )
            .await?;
        assert_eq!(duplicate.results[0].status, status);
        assert_eq!(duplicate.version, added.version);
    }
    let unavailable = repo
        .manual_add_collection_items(
            id,
            manual_add_request(
                &[(MediaID::Movie(MovieID(Uuid::now_v7())), None)],
                Some(1),
                None,
            ),
            None,
        )
        .await?;
    assert_eq!(
        unavailable.results[0].status,
        CollectionManualAddStatus::Unavailable
    );
    assert_eq!(unavailable.version, added.version);
    let empty = repo
        .manual_add_collection_items(
            id,
            manual_add_request(&[], Some(1), None),
            None,
        )
        .await?;
    assert!(empty.results.is_empty());
    assert_eq!(empty.version, added.version);

    // Archiving has never made a manual definition unwritable; retain that
    // behavior while checking the post-archive revision under the row lock.
    let archived = repo
        .archive_collection(
            id,
            ArchiveCollectionRequest {
                expected_revision: Some(1),
                ..Default::default()
            },
            None,
        )
        .await?;
    assert_eq!(archived.version.revision, 2);
    let after_archive = repo
        .manual_add_collection_items(
            id,
            manual_add_request(&[second_item], Some(2), None),
            None,
        )
        .await?;
    assert_eq!(after_archive.version.revision, 3);
    assert_eq!(
        manual_members_and_revision(&pool, id).await?,
        (vec![(first, 1), (second, 2)], 3)
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn manual_add_atomic_concurrent_writers(pool: PgPool) -> Result<()> {
    use std::time::Duration;

    let repo = PostgresCollectionRepository::new(pool.clone());
    let first = Uuid::now_v7();
    let second = Uuid::now_v7();
    seed_movie(&pool, first, Uuid::now_v7(), "First", true).await?;
    seed_movie(&pool, second, Uuid::now_v7(), "Second", true).await?;

    for expected_revision in [Some(0), None] {
        let id = repo
            .create_collection(create_request("Concurrent adds"))
            .await?
            .summary
            .identity
            .id;
        let mut blocker = pool.begin().await?;
        // NO KEY UPDATE permits membership foreign-key checks. Old pool-based
        // inserts could commit before blocking at the later revision bump.
        sqlx::query(
            "SELECT id FROM collection_definitions WHERE id = $1 FOR NO KEY UPDATE",
        )
        .bind(id.to_uuid())
        .fetch_one(&mut *blocker)
        .await?;
        let spawn_writer = |media_id, position| {
            let repo = repo.clone();
            tokio::spawn(async move {
                repo.manual_add_collection_items(
                    id,
                    manual_add_request(
                        &[(MediaID::Movie(MovieID(media_id)), position)],
                        expected_revision,
                        None,
                    ),
                    None,
                )
                .await
            })
        };
        let first_writer = spawn_writer(first, expected_revision.map(|_| 10));
        let second_writer = spawn_writer(second, expected_revision.map(|_| 20));
        // Wait for both real queries to reach the lock; no scheduling sleep is
        // used to guess that the race happened. Each sqlx::test has its own DB.
        let waiting = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let blocked = sqlx::query_scalar::<_, i64>(
                    "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'",
                )
                .fetch_one(&pool)
                .await?;
                if blocked >= 2 {
                    break Ok::<_, sqlx::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        let before_release = manual_members_and_revision(&pool, id).await?;
        blocker.commit().await?;
        let first_result = first_writer.await?;
        let second_result = second_writer.await?;
        waiting??;
        assert_eq!(before_release, (vec![], 0));

        let (members, revision) =
            manual_members_and_revision(&pool, id).await?;
        if expected_revision.is_some() {
            let (winner, loser, winner_id, position) = match (
                first_result,
                second_result,
            ) {
                (Ok(winner), Err(loser)) => (winner, loser, first, 10),
                (Err(loser), Ok(winner)) => (winner, loser, second, 20),
                results => panic!(
                    "expected one success and one revision conflict: {results:?}"
                ),
            };
            assert!(matches!(loser, MediaError::Conflict(_)));
            assert_eq!(
                winner.results[0].status,
                CollectionManualAddStatus::Added
            );
            assert_eq!(winner.version.revision, 1);
            assert_eq!(members, vec![(winner_id, position)]);
            assert_eq!(revision, 1);
        } else {
            let first_result = first_result?;
            let second_result = second_result?;
            assert_eq!(
                first_result.results[0].status,
                CollectionManualAddStatus::Added
            );
            assert_eq!(
                second_result.results[0].status,
                CollectionManualAddStatus::Added
            );
            let mut revisions = [
                first_result.version.revision,
                second_result.version.revision,
            ];
            revisions.sort_unstable();
            assert_eq!(revisions, [1, 2]);
            assert_eq!(
                members
                    .iter()
                    .map(|(_, position)| *position)
                    .collect::<Vec<_>>(),
                vec![1, 2]
            );
            assert_eq!(
                members
                    .iter()
                    .map(|(media_id, _)| *media_id)
                    .collect::<std::collections::HashSet<_>>(),
                [first, second]
                    .into_iter()
                    .collect::<std::collections::HashSet<_>>()
            );
            assert_eq!(revision, 2);
        }
    }
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn manual_remove_atomic_conflict_preserves_membership(
    pool: PgPool,
) -> Result<()> {
    use std::time::Duration;

    let repo = PostgresCollectionRepository::new(pool.clone());
    let movie = Uuid::now_v7();
    let media = MediaID::Movie(MovieID(movie));
    let key = CollectionMemberKey::for_media(&media);
    seed_movie(&pool, movie, Uuid::now_v7(), "Saved title", true).await?;

    for replace_member in [false, true] {
        let id = repo
            .create_collection(create_request("Guarded undo"))
            .await?
            .summary
            .identity
            .id;
        repo.manual_add_collection_items(
            id,
            manual_add_request(&[(media, None)], Some(0), None),
            None,
        )
        .await?;
        let mut blocker = pool.begin().await?;
        sqlx::query(
            "SELECT id FROM collection_definitions WHERE id = $1 FOR NO KEY UPDATE",
        )
        .bind(id.to_uuid())
        .fetch_one(&mut *blocker)
        .await?;
        if replace_member {
            // Hold a legacy pool-based DELETE before its mutation too, so a
            // competing remove/re-add can complete while its check is stale.
            sqlx::query(
                "LOCK TABLE collection_manual_memberships IN SHARE MODE",
            )
            .execute(&mut *blocker)
            .await?;
        }
        let writer_repo = repo.clone();
        let writer_key = key.clone();
        let writer = tokio::spawn(async move {
            writer_repo
                .manual_remove_collection_items(
                    id,
                    ManualRemoveCollectionItemsRequest {
                        item_keys: vec![writer_key],
                        expected_revision: Some(1),
                    },
                )
                .await
        });
        let waiting = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let blocked = sqlx::query_scalar::<_, i64>(
                    "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'",
                )
                .fetch_one(&pool)
                .await?;
                if blocked >= 1 {
                    break Ok::<_, sqlx::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        let before_release = manual_members_and_revision(&pool, id).await?;
        let replacement_id = Uuid::now_v7();
        if replace_member {
            sqlx::query(
                "DELETE FROM collection_manual_memberships WHERE collection_id = $1 AND item_key = $2",
            )
            .bind(id.to_uuid())
            .bind(key.as_str())
            .execute(&mut *blocker)
            .await?;
            sqlx::query(
                "INSERT INTO collection_manual_memberships (id, collection_id, item_key, media_type, media_id, title_snapshot, position_key) VALUES ($1, $2, $3, 'movie', $4, 'Saved again by another action', 1)",
            )
            .bind(replacement_id)
            .bind(id.to_uuid())
            .bind(key.as_str())
            .bind(movie)
            .execute(&mut *blocker)
            .await?;
        }
        let concurrent_revision = if replace_member { 3_i64 } else { 2_i64 };
        sqlx::query(
            "UPDATE collection_definitions SET revision = $2, etag = concat('collection:', id::text, ':v', $2), updated_at = NOW() WHERE id = $1",
        )
        .bind(id.to_uuid())
        .bind(concurrent_revision)
        .execute(&mut *blocker)
        .await?;
        blocker.commit().await?;
        let result = writer.await?;
        waiting??;
        assert_eq!(before_release, (vec![(movie, 1)], 1));
        assert!(matches!(result, Err(MediaError::Conflict(_))), "{result:?}");
        assert_eq!(
            manual_members_and_revision(&pool, id).await?,
            (vec![(movie, 1)], concurrent_revision)
        );
        if replace_member {
            let actual_id = sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM collection_manual_memberships WHERE collection_id = $1 AND item_key = $2",
            )
            .bind(id.to_uuid())
            .bind(key.as_str())
            .fetch_one(&pool)
            .await?;
            assert_eq!(actual_id, replacement_id);
        }
    }
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn manual_remove_atomic_receipts_and_noops(pool: PgPool) -> Result<()> {
    let repo = PostgresCollectionRepository::new(pool.clone());
    let movie = Uuid::now_v7();
    let media = MediaID::Movie(MovieID(movie));
    let key = CollectionMemberKey::for_media(&media);
    let missing = CollectionMemberKey::for_media(&MediaID::Movie(MovieID(
        Uuid::now_v7(),
    )));
    seed_movie(&pool, movie, Uuid::now_v7(), "Saved title", true).await?;
    let id = repo
        .create_collection(create_request("Remove outcomes"))
        .await?
        .summary
        .identity
        .id;
    let added = repo
        .manual_add_collection_items(
            id,
            manual_add_request(&[(media, None)], Some(0), None),
            None,
        )
        .await?;
    for item_keys in [vec![], vec![missing.clone()]] {
        let response = repo
            .manual_remove_collection_items(
                id,
                ManualRemoveCollectionItemsRequest {
                    item_keys: item_keys.clone(),
                    expected_revision: Some(1),
                },
            )
            .await?;
        assert!(response.removed_item_keys.is_empty());
        assert_eq!(response.missing_item_keys, item_keys);
        assert_eq!(response.version, added.version);
    }
    let stale = repo
        .manual_remove_collection_items(
            id,
            ManualRemoveCollectionItemsRequest {
                item_keys: vec![key.clone()],
                expected_revision: Some(0),
            },
        )
        .await;
    assert!(matches!(stale, Err(MediaError::Conflict(_))));
    assert_eq!(
        manual_members_and_revision(&pool, id).await?,
        (vec![(movie, 1)], 1)
    );
    let response = repo
        .manual_remove_collection_items(
            id,
            ManualRemoveCollectionItemsRequest {
                item_keys: vec![key.clone(), missing.clone()],
                expected_revision: Some(1),
            },
        )
        .await?;
    assert_eq!(response.removed_item_keys, vec![key.clone()]);
    assert_eq!(response.missing_item_keys, vec![missing]);
    assert_eq!(response.version.revision, 2);
    assert_eq!(manual_members_and_revision(&pool, id).await?, (vec![], 2));
    let retry = repo
        .manual_remove_collection_items(
            id,
            ManualRemoveCollectionItemsRequest {
                item_keys: vec![key.clone()],
                expected_revision: Some(2),
            },
        )
        .await?;
    assert!(retry.removed_item_keys.is_empty());
    assert_eq!(retry.missing_item_keys, vec![key]);
    assert_eq!(retry.version, response.version);
    Ok(())
}

fn dynamic_request(
    title: &str,
    rule: DynamicCollectionRule,
) -> CreateCollectionRequest {
    CreateCollectionRequest {
        kind: CollectionKind::DynamicRule,
        source: CollectionSource::DynamicRule,
        rule: Some(rule),
        ..create_request(title)
    }
}

fn field_predicate(
    field: CollectionRuleField,
    operator: CollectionRuleOperator,
    value: CollectionRuleValue,
) -> CollectionRulePredicate {
    CollectionRulePredicate::Field {
        field,
        operator,
        value,
    }
}

fn all_rule(
    clauses: Vec<CollectionRulePredicate>,
    sort: CollectionSortPolicy,
    limit: CollectionLimitPolicy,
) -> DynamicCollectionRule {
    DynamicCollectionRule {
        predicate: CollectionRulePredicate::All { clauses },
        sort,
        limit,
        ..Default::default()
    }
}

fn sort_by(
    field: CollectionSortField,
    direction: CollectionSortDirection,
) -> CollectionSortPolicy {
    CollectionSortPolicy {
        keys: vec![CollectionSortKey {
            field,
            direction,
            nulls: CollectionSortNulls::Last,
            user_id: None,
        }],
        ..Default::default()
    }
}

async fn seed_movie(
    pool: &PgPool,
    movie_id: Uuid,
    file_id: Uuid,
    title: &str,
    available: bool,
) -> Result<()> {
    let library_id = movie_library_id();
    let file_path = format!("/fixture/collections/{file_id}.mkv");
    sqlx::query(
        r#"
        INSERT INTO media_files (
            id,
            library_id,
            media_id,
            media_type,
            file_path,
            filename,
            file_size,
            is_available,
            tombstoned_at,
            tombstone_reason
        )
        VALUES ($1, $2, $3, 'movie', $4, $5, 100, $6,
                CASE WHEN $6 THEN NULL ELSE NOW() END,
                CASE WHEN $6 THEN NULL ELSE 'fixture tombstone' END)
        "#,
    )
    .bind(file_id)
    .bind(library_id.as_uuid())
    .bind(movie_id)
    .bind(&file_path)
    .bind(format!("{title}.mkv"))
    .bind(available)
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO movie_references (id, library_id, file_id, tmdb_id, title, batch_id)
        VALUES ($1, $2, $3, $4, $5, 1)
        "#,
    )
    .bind(movie_id)
    .bind(library_id.as_uuid())
    .bind(file_id)
    .bind((movie_id.as_u128() % 10_000_000) as i64)
    .bind(title)
    .execute(pool)
    .await?;

    Ok(())
}

async fn set_file_discovered_at(
    pool: &PgPool,
    file_id: Uuid,
    discovered_at: &str,
) -> Result<()> {
    sqlx::query("UPDATE media_files SET discovered_at = $2 WHERE id = $1")
        .bind(file_id)
        .bind(discovered_at.parse::<chrono::DateTime<chrono::Utc>>()?)
        .execute(pool)
        .await?;
    Ok(())
}

async fn seed_movie_metadata(
    pool: &PgPool,
    movie_id: Uuid,
    title: &str,
    release_date: &str,
    genres: &[&str],
) -> Result<()> {
    let image_id = Uuid::now_v7();
    sqlx::query(
        r#"
        INSERT INTO tmdb_image_variants (
            id,
            image_variant,
            tmdb_path,
            media_id,
            media_type,
            width,
            height,
            vote_avg,
            vote_cnt,
            is_primary
        ) VALUES ($1, 'poster', $2, $3, 'movie', 500, 750, 1.0, 1, TRUE)
        "#,
    )
    .bind(image_id)
    .bind(format!("/{movie_id}.jpg"))
    .bind(movie_id)
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO movie_metadata (
            movie_id,
            library_id,
            batch_id,
            tmdb_id,
            title,
            release_date,
            runtime,
            vote_average,
            popularity,
            primary_poster_image_id
        ) VALUES ($1, $2, 1, $3, $4, $5, 120, 7.5, 10.0, $6)
        "#,
    )
    .bind(movie_id)
    .bind(movie_library_id().as_uuid())
    .bind((movie_id.as_u128() % 10_000_000) as i64)
    .bind(title)
    .bind(chrono::NaiveDate::parse_from_str(release_date, "%Y-%m-%d")?)
    .bind(image_id)
    .execute(pool)
    .await?;

    for (index, genre) in genres.iter().enumerate() {
        sqlx::query(
            r#"
            INSERT INTO movie_genres (movie_id, library_id, batch_id, genre_id, name)
            VALUES ($1, $2, 1, $3, $4)
            "#,
        )
        .bind(movie_id)
        .bind(movie_library_id().as_uuid())
        .bind(i64::try_from(index + 1)?)
        .bind(*genre)
        .execute(pool)
        .await?;
    }

    Ok(())
}

async fn seed_person(pool: &PgPool, tmdb_id: i64, name: &str) -> Result<Uuid> {
    let person_id = Uuid::now_v7();
    sqlx::query(
        r#"
        INSERT INTO persons (id, tmdb_id, name)
        VALUES ($1, $2, $3)
        "#,
    )
    .bind(person_id)
    .bind(tmdb_id)
    .bind(name)
    .execute(pool)
    .await?;
    Ok(person_id)
}

async fn seed_episode_actor(
    pool: &PgPool,
    episode_id: Uuid,
    person_id: Uuid,
    person_tmdb_id: i64,
    character: &str,
) -> Result<()> {
    sqlx::query(
        r#"
        INSERT INTO episode_cast (
            episode_id,
            person_tmdb_id,
            person_id,
            credit_id,
            "character",
            order_index
        ) VALUES ($1, $2, $3, $4, $5, 0)
        "#,
    )
    .bind(episode_id)
    .bind(person_tmdb_id)
    .bind(person_id)
    .bind(format!("credit-{episode_id}-{person_tmdb_id}"))
    .bind(character)
    .execute(pool)
    .await?;
    Ok(())
}

async fn seed_tv_episode(
    pool: &PgPool,
    series_id: Uuid,
    season_id: Uuid,
    episode_id: Uuid,
    file_id: Uuid,
    season_number: i16,
    episode_number: i16,
    series_title: &str,
    episode_title: &str,
    available: bool,
) -> Result<()> {
    let library_id = tv_library_id();
    sqlx::query(
        r#"
        INSERT INTO series (id, library_id, tmdb_id, title)
        VALUES ($1, $2, $3, $4)
        ON CONFLICT (id) DO NOTHING
        "#,
    )
    .bind(series_id)
    .bind(library_id.as_uuid())
    .bind((series_id.as_u128() % 10_000_000) as i64)
    .bind(series_title)
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO season_references (
            id,
            series_id,
            season_number,
            tmdb_series_id,
            library_id
        ) VALUES ($1, $2, $3, $4, $5)
        ON CONFLICT (series_id, season_number) DO NOTHING
        "#,
    )
    .bind(season_id)
    .bind(series_id)
    .bind(season_number)
    .bind((series_id.as_u128() % 10_000_000) as i64)
    .bind(library_id.as_uuid())
    .execute(pool)
    .await?;

    let file_path = format!("/fixture/collections/{file_id}.mkv");
    sqlx::query(
        r#"
        INSERT INTO media_files (
            id,
            library_id,
            media_id,
            media_type,
            file_path,
            filename,
            file_size,
            is_available,
            tombstoned_at,
            tombstone_reason
        )
        VALUES ($1, $2, $3, 'episode', $4, $5, 100, $6,
                CASE WHEN $6 THEN NULL ELSE NOW() END,
                CASE WHEN $6 THEN NULL ELSE 'fixture tombstone' END)
        "#,
    )
    .bind(file_id)
    .bind(library_id.as_uuid())
    .bind(episode_id)
    .bind(&file_path)
    .bind(format!("{episode_title}.mkv"))
    .bind(available)
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO episode_references (
            id,
            series_id,
            season_id,
            file_id,
            season_number,
            episode_number,
            tmdb_series_id
        ) VALUES ($1, $2, $3, $4, $5, $6, $7)
        "#,
    )
    .bind(episode_id)
    .bind(series_id)
    .bind(season_id)
    .bind(file_id)
    .bind(season_number)
    .bind(episode_number)
    .bind((series_id.as_u128() % 10_000_000) as i64)
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO episode_metadata (episode_id, tmdb_id, name)
        VALUES ($1, $2, $3)
        "#,
    )
    .bind(episode_id)
    .bind((episode_id.as_u128() % 10_000_000) as i64)
    .bind(episode_title)
    .execute(pool)
    .await?;

    Ok(())
}

async fn insert_manual_member(
    pool: &PgPool,
    collection_id: CollectionId,
    media_id: MediaID,
    title: &str,
    position: u32,
) -> Result<()> {
    let media_type = match media_id {
        MediaID::Movie(_) => CollectionMediaKind::Movie,
        MediaID::Series(_) => CollectionMediaKind::Series,
        MediaID::Season(_) => CollectionMediaKind::Season,
        MediaID::Episode(_) => CollectionMediaKind::Episode,
    };
    sqlx::query(
        r#"
        INSERT INTO collection_manual_memberships (
            collection_id,
            item_key,
            media_type,
            media_id,
            title_snapshot,
            position_key
        ) VALUES ($1, $2, ($3::text)::media_type, $4, $5, ($6::text)::numeric)
        "#,
    )
    .bind(collection_id.to_uuid())
    .bind(
        ferrex_core::api::types::collections::collection_media_stable_key(
            &media_id,
        ),
    )
    .bind(media_type.as_slug())
    .bind(*media_id.as_uuid())
    .bind(title)
    .bind(position.to_string())
    .execute(pool)
    .await?;

    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn collection_definition_crud_versions_archive_and_pagination(
    pool: PgPool,
) -> Result<()> {
    let repo = PostgresCollectionRepository::new(pool);

    let bravo = repo.create_collection(create_request("Bravo")).await?;
    assert_eq!(bravo.summary.title, "Bravo");
    assert_eq!(bravo.summary.owner, CollectionOwner::default());
    assert_eq!(bravo.summary.scope, CollectionScope::User);
    assert_eq!(bravo.summary.visibility, CollectionVisibility::Private);
    assert_eq!(bravo.summary.version.revision, 0);

    let alpha = repo.create_collection(create_request("Alpha")).await?;
    let updated = repo
        .update_collection(
            bravo.summary.identity.id,
            UpdateCollectionRequest {
                title: Some("Bravo Updated".to_string()),
                expected_revision: Some(0),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(updated.summary.title, "Bravo Updated");
    assert_eq!(updated.summary.version.revision, 1);

    let stale = repo
        .update_collection(
            bravo.summary.identity.id,
            UpdateCollectionRequest {
                title: Some("Stale".to_string()),
                expected_revision: Some(0),
                ..Default::default()
            },
        )
        .await
        .expect_err("stale revision should conflict");
    assert!(matches!(stale, MediaError::Conflict(_)));

    let archived = repo
        .archive_collection(
            bravo.summary.identity.id,
            ArchiveCollectionRequest {
                expected_revision: Some(1),
                reason: Some("done".to_string()),
                ..Default::default()
            },
            None,
        )
        .await?;
    assert!(archived.archived_at.is_some());
    assert_eq!(archived.version.revision, 2);

    let visible = repo
        .list_collections(
            ListCollectionsRequest::default(),
            CollectionReadMode::Normal,
        )
        .await?;
    assert_eq!(visible.collections.len(), 1);
    assert_eq!(
        visible.collections[0].identity.id,
        alpha.summary.identity.id
    );

    let first_page = repo
        .list_collections(
            ListCollectionsRequest {
                page:
                    ferrex_core::api::types::collections::CollectionPagination {
                        cursor: None,
                        limit: 1,
                    },
                include_archived: true,
                ..Default::default()
            },
            CollectionReadMode::Admin,
        )
        .await?;
    assert_eq!(first_page.collections.len(), 1);
    assert_eq!(first_page.page.total, 2);
    assert!(first_page.page.next_cursor.is_some());

    let detail = repo
        .get_collection_detail(
            bravo.summary.identity.id,
            GetCollectionDetailRequest::default(),
            CollectionReadMode::Admin,
        )
        .await?
        .expect("archived collection detail is still available by id");
    assert_eq!(detail.summary.timestamps.archived_at, archived.archived_at);

    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn collection_resolver_reports_mixed_media_availability(
    pool: PgPool,
) -> Result<()> {
    let repo = PostgresCollectionRepository::new(pool.clone());
    let available_movie = uuid("10000000-0000-7000-8000-000000000001");
    let tombstoned_movie = uuid("10000000-0000-7000-8000-000000000002");
    let series_id = uuid("10000000-0000-7000-8000-000000000003");
    let available_season = uuid("10000000-0000-7000-8000-000000000004");
    let available_episode = uuid("10000000-0000-7000-8000-000000000005");
    let tombstoned_season = uuid("10000000-0000-7000-8000-000000000006");
    let tombstoned_episode = uuid("10000000-0000-7000-8000-000000000007");
    let missing_episode = uuid("10000000-0000-7000-8000-000000000008");

    seed_movie(
        &pool,
        available_movie,
        uuid("20000000-0000-7000-8000-000000000001"),
        "Available Movie",
        true,
    )
    .await?;
    seed_movie(
        &pool,
        tombstoned_movie,
        uuid("20000000-0000-7000-8000-000000000002"),
        "Tombstoned Movie",
        false,
    )
    .await?;
    seed_tv_episode(
        &pool,
        series_id,
        available_season,
        available_episode,
        uuid("20000000-0000-7000-8000-000000000003"),
        1,
        1,
        "Available Series",
        "Available Episode",
        true,
    )
    .await?;
    seed_tv_episode(
        &pool,
        series_id,
        tombstoned_season,
        tombstoned_episode,
        uuid("20000000-0000-7000-8000-000000000004"),
        2,
        1,
        "Available Series",
        "Tombstoned Episode",
        false,
    )
    .await?;

    let resolved = repo
        .resolve_collection_items(&[
            CollectionItemIdentity::new(MediaID::Movie(MovieID(
                available_movie,
            ))),
            CollectionItemIdentity::new(MediaID::Movie(MovieID(
                tombstoned_movie,
            ))),
            CollectionItemIdentity::new(MediaID::Series(SeriesID(series_id))),
            CollectionItemIdentity::new(MediaID::Season(SeasonID(
                tombstoned_season,
            ))),
            CollectionItemIdentity::new(MediaID::Episode(EpisodeID(
                missing_episode,
            ))),
        ])
        .await?;

    let statuses: Vec<_> = resolved
        .iter()
        .map(|item| item.availability.status)
        .collect();
    assert_eq!(
        statuses,
        vec![
            CollectionMemberAvailabilityStatus::Available,
            CollectionMemberAvailabilityStatus::Tombstoned,
            CollectionMemberAvailabilityStatus::Available,
            CollectionMemberAvailabilityStatus::Tombstoned,
            CollectionMemberAvailabilityStatus::Missing,
        ]
    );
    assert_eq!(resolved[2].title.as_deref(), Some("Available Series"));

    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn collection_item_reads_filter_normal_and_admin_modes(
    pool: PgPool,
) -> Result<()> {
    let repo = PostgresCollectionRepository::new(pool.clone());
    let collection = repo
        .create_collection(create_request("Mixed availability"))
        .await?;
    let available_movie = uuid("30000000-0000-7000-8000-000000000001");
    let tombstoned_movie = uuid("30000000-0000-7000-8000-000000000002");
    let missing_movie = uuid("30000000-0000-7000-8000-000000000003");

    seed_movie(
        &pool,
        available_movie,
        uuid("40000000-0000-7000-8000-000000000001"),
        "Available Movie",
        true,
    )
    .await?;
    seed_movie(
        &pool,
        tombstoned_movie,
        uuid("40000000-0000-7000-8000-000000000002"),
        "Tombstoned Movie",
        false,
    )
    .await?;

    insert_manual_member(
        &pool,
        collection.summary.identity.id,
        MediaID::Movie(MovieID(available_movie)),
        "Available Movie",
        1,
    )
    .await?;
    insert_manual_member(
        &pool,
        collection.summary.identity.id,
        MediaID::Movie(MovieID(tombstoned_movie)),
        "Tombstoned Movie",
        2,
    )
    .await?;
    insert_manual_member(
        &pool,
        collection.summary.identity.id,
        MediaID::Movie(MovieID(missing_movie)),
        "Missing Movie",
        3,
    )
    .await?;

    let normal = repo
        .list_collection_items(
            collection.summary.identity.id,
            ListCollectionItemsRequest::default(),
            CollectionReadMode::Normal,
        )
        .await?;
    assert_eq!(normal.items.len(), 1);
    assert_eq!(normal.items[0].title, "Available Movie");
    assert_eq!(
        normal.items[0].availability.status,
        CollectionMemberAvailabilityStatus::Available
    );

    let admin = repo
        .list_collection_items(
            collection.summary.identity.id,
            ListCollectionItemsRequest::default(),
            CollectionReadMode::Admin,
        )
        .await?;
    assert_eq!(admin.items.len(), 3);
    let statuses: Vec<_> = admin
        .items
        .iter()
        .map(|item| item.availability.status)
        .collect();
    assert_eq!(
        statuses,
        vec![
            CollectionMemberAvailabilityStatus::Available,
            CollectionMemberAvailabilityStatus::Tombstoned,
            CollectionMemberAvailabilityStatus::Missing,
        ]
    );

    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn dynamic_rule_preview_evaluates_required_examples_with_availability(
    pool: PgPool,
) -> Result<()> {
    let repo = PostgresCollectionRepository::new(pool.clone());

    let action_adventure = uuid("50000000-0000-7000-8000-000000000001");
    let action_only = uuid("50000000-0000-7000-8000-000000000002");
    let tombstoned_action_adventure =
        uuid("50000000-0000-7000-8000-000000000003");
    seed_movie(
        &pool,
        action_adventure,
        uuid("51000000-0000-7000-8000-000000000001"),
        "Brave Quest",
        true,
    )
    .await?;
    seed_movie_metadata(
        &pool,
        action_adventure,
        "Brave Quest",
        "2010-01-01",
        &["Action", "Adventure"],
    )
    .await?;
    seed_movie(
        &pool,
        action_only,
        uuid("51000000-0000-7000-8000-000000000002"),
        "Solo Action",
        true,
    )
    .await?;
    seed_movie_metadata(
        &pool,
        action_only,
        "Solo Action",
        "2011-01-01",
        &["Action"],
    )
    .await?;
    seed_movie(
        &pool,
        tombstoned_action_adventure,
        uuid("51000000-0000-7000-8000-000000000003"),
        "Lost Quest",
        false,
    )
    .await?;
    seed_movie_metadata(
        &pool,
        tombstoned_action_adventure,
        "Lost Quest",
        "2012-01-01",
        &["Action", "Adventure"],
    )
    .await?;

    let action_adventure_rule = all_rule(
        vec![
            field_predicate(
                CollectionRuleField::MediaType,
                CollectionRuleOperator::Equals,
                CollectionRuleValue::MediaType(CollectionMediaKind::Movie),
            ),
            field_predicate(
                CollectionRuleField::Genre,
                CollectionRuleOperator::ContainsAll,
                CollectionRuleValue::Strings(vec![
                    "Action".to_string(),
                    "Adventure".to_string(),
                ]),
            ),
        ],
        sort_by(CollectionSortField::Title, CollectionSortDirection::Asc),
        CollectionLimitPolicy::default(),
    );
    let normal = repo
        .preview_collection_rule(
            PreviewCollectionRuleRequest {
                rule: action_adventure_rule.clone(),
                page: Default::default(),
            },
            CollectionReadMode::Normal,
        )
        .await?;
    assert_eq!(
        normal
            .items
            .iter()
            .map(|item| item.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Brave Quest"]
    );
    assert_eq!(normal.materialization.total_count, 2);
    assert_eq!(normal.materialization.visible_count, 1);

    let admin = repo
        .preview_collection_rule(
            PreviewCollectionRuleRequest {
                rule: action_adventure_rule,
                page: Default::default(),
            },
            CollectionReadMode::Admin,
        )
        .await?;
    assert_eq!(admin.items.len(), 2);
    assert!(admin.items.iter().any(|item| {
        item.title == "Lost Quest"
            && item.availability.status
                == CollectionMemberAvailabilityStatus::Tombstoned
    }));

    let series_id = uuid("52000000-0000-7000-8000-000000000001");
    let season_id = uuid("52000000-0000-7000-8000-000000000002");
    let actor_episode = uuid("52000000-0000-7000-8000-000000000003");
    seed_tv_episode(
        &pool,
        series_id,
        season_id,
        actor_episode,
        uuid("52000000-0000-7000-8000-000000000004"),
        1,
        1,
        "Actor Show",
        "Pilot",
        true,
    )
    .await?;
    let actor_tmdb_id = 4242;
    let actor_id = seed_person(&pool, actor_tmdb_id, "Ada Actor").await?;
    seed_episode_actor(&pool, actor_episode, actor_id, actor_tmdb_id, "Hero")
        .await?;
    let actor_rule = all_rule(
        vec![
            field_predicate(
                CollectionRuleField::MediaType,
                CollectionRuleOperator::Equals,
                CollectionRuleValue::MediaType(CollectionMediaKind::Episode),
            ),
            field_predicate(
                CollectionRuleField::Person,
                CollectionRuleOperator::Contains,
                CollectionRuleValue::Person(CollectionPersonRuleValue {
                    role: CollectionPersonRole::Actor,
                    name: Some("Ada Actor".to_string()),
                    tmdb_id: None,
                }),
            ),
        ],
        sort_by(CollectionSortField::Title, CollectionSortDirection::Asc),
        CollectionLimitPolicy::default(),
    );
    let actor_preview = repo
        .preview_collection_rule(
            PreviewCollectionRuleRequest {
                rule: actor_rule,
                page: Default::default(),
            },
            CollectionReadMode::Normal,
        )
        .await?;
    assert_eq!(actor_preview.items.len(), 1);
    assert_eq!(
        actor_preview.items[0].media_id,
        MediaID::Episode(EpisodeID(actor_episode))
    );

    let recent_a = uuid("53000000-0000-7000-8000-000000000001");
    let recent_b = uuid("53000000-0000-7000-8000-000000000002");
    let recent_c = uuid("53000000-0000-7000-8000-000000000003");
    let recent_a_file = uuid("53000000-0000-7000-8000-000000000011");
    let recent_b_file = uuid("53000000-0000-7000-8000-000000000012");
    let recent_c_file = uuid("53000000-0000-7000-8000-000000000013");
    for (movie, file, title, discovered_at) in [
        (recent_a, recent_a_file, "Recent A", "2030-01-01T00:00:00Z"),
        (recent_b, recent_b_file, "Recent B", "2030-01-03T00:00:00Z"),
        (recent_c, recent_c_file, "Recent C", "2030-01-02T00:00:00Z"),
    ] {
        seed_movie(&pool, movie, file, title, true).await?;
        seed_movie_metadata(&pool, movie, title, "2015-01-01", &["Drama"])
            .await?;
        set_file_discovered_at(&pool, file, discovered_at).await?;
    }
    let recent_rule = all_rule(
        vec![
            field_predicate(
                CollectionRuleField::MediaType,
                CollectionRuleOperator::Equals,
                CollectionRuleValue::MediaType(CollectionMediaKind::Movie),
            ),
            field_predicate(
                CollectionRuleField::LibraryId,
                CollectionRuleOperator::Equals,
                CollectionRuleValue::Uuid(movie_library_id().to_uuid()),
            ),
        ],
        sort_by(
            CollectionSortField::RecentlyAdded,
            CollectionSortDirection::Desc,
        ),
        CollectionLimitPolicy {
            max_items: Some(2),
            ..Default::default()
        },
    );
    let recent_preview = repo
        .preview_collection_rule(
            PreviewCollectionRuleRequest {
                rule: recent_rule,
                page: Default::default(),
            },
            CollectionReadMode::Normal,
        )
        .await?;
    assert_eq!(
        recent_preview
            .items
            .iter()
            .map(|item| item.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Recent B", "Recent C"]
    );

    sqlx::query("UPDATE episode_metadata SET air_date = '2031-05-01' WHERE episode_id = $1")
        .bind(actor_episode)
        .execute(&pool)
        .await?;
    let released_rule = DynamicCollectionRule {
        sort: sort_by(
            CollectionSortField::RecentlyReleased,
            CollectionSortDirection::Desc,
        ),
        limit: CollectionLimitPolicy {
            max_items: Some(2),
            ..Default::default()
        },
        ..Default::default()
    };
    let released_preview = repo
        .preview_collection_rule(
            PreviewCollectionRuleRequest {
                rule: released_rule,
                page: Default::default(),
            },
            CollectionReadMode::Normal,
        )
        .await?;
    assert_eq!(released_preview.items.len(), 2);
    assert_eq!(
        released_preview.items[0].media_id,
        MediaID::Episode(EpisodeID(actor_episode))
    );

    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn dynamic_rule_sorting_limits_after_null_safe_tiebreaks(
    pool: PgPool,
) -> Result<()> {
    let repo = PostgresCollectionRepository::new(pool.clone());
    let first_tie = uuid("54000000-0000-7000-8000-000000000001");
    let second_tie = uuid("54000000-0000-7000-8000-000000000002");
    let undated = uuid("54000000-0000-7000-8000-000000000003");
    for (movie_id, file_id, title) in [
        (
            first_tie,
            uuid("54000000-0000-7000-8000-000000000011"),
            "Release Tie A",
        ),
        (
            second_tie,
            uuid("54000000-0000-7000-8000-000000000012"),
            "Release Tie B",
        ),
        (
            undated,
            uuid("54000000-0000-7000-8000-000000000013"),
            "Undated Release",
        ),
    ] {
        seed_movie(&pool, movie_id, file_id, title, true).await?;
    }
    seed_movie_metadata(
        &pool,
        first_tie,
        "Release Tie A",
        "2025-01-01",
        &["Drama"],
    )
    .await?;
    seed_movie_metadata(
        &pool,
        second_tie,
        "Release Tie B",
        "2025-01-01",
        &["Drama"],
    )
    .await?;

    let rule = DynamicCollectionRule {
        sort: CollectionSortPolicy {
            keys: vec![CollectionSortKey {
                field: CollectionSortField::ReleaseDate,
                direction: CollectionSortDirection::Desc,
                nulls: CollectionSortNulls::Last,
                user_id: None,
            }],
            ..Default::default()
        },
        limit: CollectionLimitPolicy {
            max_items: Some(2),
            ..Default::default()
        },
        ..Default::default()
    };
    let preview = repo
        .preview_collection_rule(
            PreviewCollectionRuleRequest {
                rule,
                page: Default::default(),
            },
            CollectionReadMode::Normal,
        )
        .await?;

    assert_eq!(preview.items.len(), 2);
    assert_eq!(preview.materialization.total_count, 2);
    assert_eq!(
        preview
            .items
            .iter()
            .map(|item| item.media_id)
            .collect::<Vec<_>>(),
        vec![
            MediaID::Movie(MovieID(first_tie)),
            MediaID::Movie(MovieID(second_tie))
        ]
    );

    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn system_discovery_collections_seed_and_mark_scoped_materializations_stale(
    pool: PgPool,
) -> Result<()> {
    let repo = PostgresCollectionRepository::new(pool.clone());
    let user_id = uuid("5f000000-0000-7000-8000-000000000001");
    sqlx::query(
        r#"
        INSERT INTO users (id, username, display_name)
        VALUES ($1, 'systemdiscovery', 'System Discovery')
        "#,
    )
    .bind(user_id)
    .execute(&pool)
    .await?;

    let movie_id = uuid("5f000000-0000-7000-8000-000000000002");
    seed_movie(
        &pool,
        movie_id,
        uuid("5f000000-0000-7000-8000-000000000003"),
        "System Recent",
        true,
    )
    .await?;

    let definitions = system_global_explore_collections(user_id);
    let seed = repo.ensure_system_collections(&definitions).await?;
    assert_eq!(seed.requested, 3);
    assert_eq!(seed.upserted, 3);

    let recently_added = definitions
        .iter()
        .find(|definition| {
            definition.shelf == SystemDiscoveryShelf::RecentlyAddedMovies
        })
        .expect("recently added definition");
    let collection_uuid = sqlx::query_scalar::<_, Uuid>(
        r#"
        SELECT id
        FROM collection_definitions
        WHERE stable_key = $1
          AND kind = 'system'
          AND source = 'system'
        "#,
    )
    .bind(&recently_added.stable_key)
    .fetch_one(&pool)
    .await?;
    let collection_id = CollectionId(collection_uuid);

    let rule_hash = sqlx::query_scalar::<_, String>(
        "SELECT rule_hash FROM collection_dynamic_rules WHERE collection_id = $1",
    )
    .bind(collection_uuid)
    .fetch_one(&pool)
    .await?;
    assert_eq!(rule_hash, recently_added.rule.rule_hash()?);

    let placement_count = sqlx::query_scalar::<_, i64>(
        r#"
        SELECT COUNT(*)
        FROM collection_shelf_placements
        WHERE collection_id = $1
          AND surface = 'home'
          AND shelf_key = 'discovery:home'
          AND placement_scope = 'user'
        "#,
    )
    .bind(collection_uuid)
    .fetch_one(&pool)
    .await?;
    assert_eq!(placement_count, 1);

    let refresh = repo
        .refresh_collection_rule(
            collection_id,
            RefreshCollectionRuleRequest {
                force: true,
                expected_rule_hash: None,
            },
        )
        .await?;
    assert_eq!(
        refresh.materialization.state,
        CollectionMaterializationState::Ready
    );
    assert_eq!(refresh.materialization.visible_count, 1);

    let other_user = uuid("5f000000-0000-7000-8000-000000000004");
    let other_user_response = repo
        .mark_system_collections_stale(
            MarkSystemCollectionsStaleRequest::watch_state(
                other_user,
                Some(movie_library_id()),
            ),
        )
        .await?;
    assert_eq!(other_user_response.materializations_marked_stale, 0);

    let watch_response = repo
        .mark_system_collections_stale(
            MarkSystemCollectionsStaleRequest::watch_state(
                user_id,
                Some(movie_library_id()),
            ),
        )
        .await?;
    assert_eq!(watch_response.materializations_marked_stale, 1);
    let stale = sqlx::query_as::<
        _,
        (
            String,
            Option<chrono::DateTime<chrono::Utc>>,
            Option<String>,
        ),
    >(
        r#"
        SELECT state::text, stale_at, stale_reason
        FROM collection_materializations
        WHERE collection_id = $1
        "#,
    )
    .bind(collection_uuid)
    .fetch_one(&pool)
    .await?;
    assert_eq!(stale.0, "stale");
    assert!(stale.1.is_some());
    assert_eq!(
        stale.2.as_deref(),
        Some("system discovery watch-state change")
    );

    repo.refresh_collection_rule(
        collection_id,
        RefreshCollectionRuleRequest {
            force: true,
            expected_rule_hash: None,
        },
    )
    .await?;
    let catalog_response = repo
        .mark_system_collections_stale(
            MarkSystemCollectionsStaleRequest::catalog(
                Some(movie_library_id()),
            ),
        )
        .await?;
    assert_eq!(catalog_response.materializations_marked_stale, 1);

    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn dynamic_rule_materialization_persists_counts_and_state_transitions(
    pool: PgPool,
) -> Result<()> {
    let repo = PostgresCollectionRepository::new(pool.clone());
    let available = uuid("60000000-0000-7000-8000-000000000001");
    let tombstoned = uuid("60000000-0000-7000-8000-000000000002");
    seed_movie(
        &pool,
        available,
        uuid("61000000-0000-7000-8000-000000000001"),
        "Materialized Available",
        true,
    )
    .await?;
    seed_movie_metadata(
        &pool,
        available,
        "Materialized Available",
        "2020-01-01",
        &["Action", "Adventure"],
    )
    .await?;
    seed_movie(
        &pool,
        tombstoned,
        uuid("61000000-0000-7000-8000-000000000002"),
        "Materialized Tombstoned",
        false,
    )
    .await?;
    seed_movie_metadata(
        &pool,
        tombstoned,
        "Materialized Tombstoned",
        "2021-01-01",
        &["Action", "Adventure"],
    )
    .await?;

    let rule = all_rule(
        vec![field_predicate(
            CollectionRuleField::Genre,
            CollectionRuleOperator::ContainsAll,
            CollectionRuleValue::Strings(vec![
                "Action".to_string(),
                "Adventure".to_string(),
            ]),
        )],
        sort_by(CollectionSortField::Title, CollectionSortDirection::Asc),
        CollectionLimitPolicy::default(),
    );
    let collection = repo
        .create_collection(dynamic_request(
            "Dynamic Materialized",
            rule.clone(),
        ))
        .await?;
    let refresh = repo
        .refresh_collection_rule(
            collection.summary.identity.id,
            RefreshCollectionRuleRequest {
                force: true,
                expected_rule_hash: None,
            },
        )
        .await?;
    assert_eq!(
        refresh.materialization.state,
        CollectionMaterializationState::Ready
    );
    assert_eq!(refresh.materialization.total_count, 2);
    assert_eq!(refresh.materialization.visible_count, 1);
    assert!(refresh.materialization.generated_at.is_some());
    assert_eq!(refresh.materialization.rule_hash, rule.rule_hash().ok());

    let normal = repo
        .list_collection_items(
            collection.summary.identity.id,
            ListCollectionItemsRequest::default(),
            CollectionReadMode::Normal,
        )
        .await?;
    assert_eq!(normal.items.len(), 1);
    assert_eq!(normal.items[0].title, "Materialized Available");
    assert_eq!(normal.materialization.visible_count, 1);

    let admin = repo
        .list_collection_items(
            collection.summary.identity.id,
            ListCollectionItemsRequest::default(),
            CollectionReadMode::Admin,
        )
        .await?;
    assert_eq!(admin.items.len(), 2);

    let persisted = sqlx::query!(
        r#"
        SELECT state::text AS "state!", rule_hash, evaluated_at, total_count, visible_count
        FROM collection_materializations
        WHERE collection_id = $1
        "#,
        collection.summary.identity.id.to_uuid(),
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(persisted.state, "ready");
    assert_eq!(persisted.total_count, 2);
    assert_eq!(persisted.visible_count, 1);
    assert!(persisted.evaluated_at.is_some());
    assert_eq!(persisted.rule_hash, rule.rule_hash()?);

    let materialized_items = sqlx::query!(
        r#"
        SELECT position, visible
        FROM collection_materialized_items
        WHERE collection_id = $1
        ORDER BY position
        "#,
        collection.summary.identity.id.to_uuid(),
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(materialized_items.len(), 2);
    assert_eq!(materialized_items[0].position, 0);

    let movie_only_rule = all_rule(
        vec![field_predicate(
            CollectionRuleField::MediaType,
            CollectionRuleOperator::Equals,
            CollectionRuleValue::MediaType(CollectionMediaKind::Movie),
        )],
        sort_by(CollectionSortField::Title, CollectionSortDirection::Asc),
        CollectionLimitPolicy::default(),
    );
    repo.update_collection(
        collection.summary.identity.id,
        UpdateCollectionRequest {
            rule: Some(movie_only_rule),
            expected_revision: Some(collection.summary.version.revision),
            ..Default::default()
        },
    )
    .await?;
    let stale = sqlx::query!(
        r#"
        SELECT state::text AS "state!", stale_at
        FROM collection_materializations
        WHERE collection_id = $1
        "#,
        collection.summary.identity.id.to_uuid(),
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(stale.state, "stale");
    assert!(stale.stale_at.is_some());

    let unsupported_rule = all_rule(
        vec![field_predicate(
            CollectionRuleField::HasSubtitles,
            CollectionRuleOperator::Equals,
            CollectionRuleValue::Boolean(true),
        )],
        CollectionSortPolicy::default(),
        CollectionLimitPolicy::default(),
    );
    let unsupported_collection = repo
        .create_collection(dynamic_request("Unsupported", unsupported_rule))
        .await?;
    let error = repo
        .refresh_collection_rule(
            unsupported_collection.summary.identity.id,
            RefreshCollectionRuleRequest {
                force: true,
                expected_rule_hash: None,
            },
        )
        .await
        .expect_err("unsupported evaluator field should fail");
    assert!(matches!(error, MediaError::InvalidMedia(_)));
    let failed = sqlx::query!(
        r#"
        SELECT state::text AS "state!", error_message
        FROM collection_materializations
        WHERE collection_id = $1
        "#,
        unsupported_collection.summary.identity.id.to_uuid(),
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(failed.state, "failed");
    assert!(failed.error_message.unwrap().contains("HasSubtitles"));

    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn dynamic_rule_materialization_uses_per_user_keys_for_watch_state(
    pool: PgPool,
) -> Result<()> {
    let repo = PostgresCollectionRepository::new(pool.clone());
    let user_id = uuid("70000000-0000-7000-8000-000000000001");
    sqlx::query(
        r#"
        INSERT INTO users (id, username, display_name)
        VALUES ($1, 'dynamicuser', 'Dynamic User')
        "#,
    )
    .bind(user_id)
    .execute(&pool)
    .await?;

    sqlx::query("UPDATE catalog_index_watch_sequence SET global_watch_ready=false WHERE account_id=$1").bind(user_id).execute(&pool).await?;
    let movie_id = uuid("70000000-0000-7000-8000-000000000002");
    seed_movie(
        &pool,
        movie_id,
        uuid("70000000-0000-7000-8000-000000000003"),
        "Watched Dynamic",
        true,
    )
    .await?;
    seed_movie_metadata(
        &pool,
        movie_id,
        "Watched Dynamic",
        "2020-01-01",
        &["Drama"],
    )
    .await?;
    sqlx::query(
        r#"
        INSERT INTO user_watch_progress (
            user_id,
            media_uuid,
            media_type,
            position,
            duration,
            last_watched,
            updated_at
        ) VALUES ($1, $2, 0, 50.0, 100.0, 1234, 1234)
        "#,
    )
    .bind(user_id)
    .bind(movie_id)
    .execute(&pool)
    .await?;

    let rule = all_rule(
        vec![field_predicate(
            CollectionRuleField::WatchStatus,
            CollectionRuleOperator::In,
            CollectionRuleValue::WatchStatus(CollectionWatchStatusRuleValue {
                user_id,
                statuses: vec![CollectionWatchStatus::InProgress],
            }),
        )],
        sort_by(CollectionSortField::Title, CollectionSortDirection::Asc),
        CollectionLimitPolicy::default(),
    );
    let collection = repo
        .create_collection(dynamic_request("Watch state", rule))
        .await?;
    let refresh = repo
        .refresh_collection_rule(
            collection.summary.identity.id,
            RefreshCollectionRuleRequest {
                force: true,
                expected_rule_hash: None,
            },
        )
        .await?;
    assert_eq!(refresh.materialization.visible_count, 1);

    let row = sqlx::query!(
        r#"
        SELECT materialization_scope, materialization_key, user_id
        FROM collection_materializations
        WHERE collection_id = $1
        "#,
        collection.summary.identity.id.to_uuid(),
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(row.materialization_scope, "user");
    assert_eq!(row.materialization_key, format!("user:{user_id}"));
    assert_eq!(row.user_id, Some(user_id));

    let canonical_key =
        format!("v1:tmdb:movie:{}", movie_id.as_u128() % 10_000_000);
    sqlx::query("INSERT INTO user_global_watch_state(owner_id,canonical_media_key,is_watched,completion_count,last_completed_at) VALUES($1,$2,true,3,9000)").bind(user_id).bind(&canonical_key).execute(&pool).await?;
    let completed_rule = all_rule(
        vec![field_predicate(
            CollectionRuleField::WatchStatus,
            CollectionRuleOperator::In,
            CollectionRuleValue::WatchStatus(CollectionWatchStatusRuleValue {
                user_id,
                statuses: vec![CollectionWatchStatus::Completed],
            }),
        )],
        sort_by(CollectionSortField::Title, CollectionSortDirection::Asc),
        CollectionLimitPolicy::default(),
    );
    let pending = repo
        .preview_collection_rule(
            PreviewCollectionRuleRequest {
                rule: completed_rule.clone(),
                page: Default::default(),
            },
            CollectionReadMode::Normal,
        )
        .await?;
    assert!(
        pending.items.is_empty(),
        "pre-seed global facts are not authoritative"
    );
    sqlx::query("UPDATE catalog_index_watch_sequence SET global_watch_ready=true,sequence=sequence+1 WHERE account_id=$1").bind(user_id).execute(&pool).await?;
    let completed = repo
        .preview_collection_rule(
            PreviewCollectionRuleRequest {
                rule: completed_rule,
                page: Default::default(),
            },
            CollectionReadMode::Normal,
        )
        .await?;
    assert_eq!(completed.items.len(), 1);
    assert_eq!(
        completed.items[0].media_id,
        MediaID::Movie(MovieID(movie_id))
    );
    let refreshed = repo
        .refresh_collection_rule(
            collection.summary.identity.id,
            RefreshCollectionRuleRequest {
                force: true,
                expected_rule_hash: None,
            },
        )
        .await?;
    assert_eq!(
        refreshed.materialization.visible_count, 1,
        "ordinary partial still matches In Progress alongside global watched"
    );
    assert_eq!(sqlx::query_scalar::<_, f32>("SELECT position FROM user_watch_progress WHERE user_id=$1 AND media_uuid=$2").bind(user_id).bind(movie_id).fetch_one(&pool).await?, 50.0);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn dynamic_rule_text_values_are_parameters_not_sql_fragments(
    pool: PgPool,
) -> Result<()> {
    let repo = PostgresCollectionRepository::new(pool.clone());
    let movie_id = uuid("80000000-0000-7000-8000-000000000001");
    seed_movie(
        &pool,
        movie_id,
        uuid("80000000-0000-7000-8000-000000000002"),
        "Safe Action",
        true,
    )
    .await?;
    seed_movie_metadata(
        &pool,
        movie_id,
        "Safe Action",
        "2020-01-01",
        &["Action"],
    )
    .await?;

    let injection_like_rule = all_rule(
        vec![field_predicate(
            CollectionRuleField::Genre,
            CollectionRuleOperator::Equals,
            CollectionRuleValue::String("Action' OR '1'='1".to_string()),
        )],
        CollectionSortPolicy::default(),
        CollectionLimitPolicy::default(),
    );
    let preview = repo
        .preview_collection_rule(
            PreviewCollectionRuleRequest {
                rule: injection_like_rule,
                page: Default::default(),
            },
            CollectionReadMode::Normal,
        )
        .await?;
    assert!(preview.items.is_empty());

    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn home_manual_source_filters_before_limit_and_hides_foreign_metadata(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::api::types::content_access::UpdateContentAccessRequest;
    use ferrex_core::database::{
        repositories::content_access::PostgresContentAccessRepository,
        repository_ports::content_access::ContentAccessRepository,
    };
    let owner = Uuid::now_v7();
    let other = Uuid::now_v7();
    for id in [owner, other] {
        sqlx::query(
            "INSERT INTO users(id,username,display_name) VALUES($1,$2,$2)",
        )
        .bind(id)
        .bind(id.to_string())
        .execute(&pool)
        .await?;
    }
    let repo = PostgresCollectionRepository::new(pool.clone());
    let access = PostgresContentAccessRepository::new(pool.clone());
    let c = access.resolve_corpus(owner).await?;
    access
        .update_policy(
            owner,
            owner,
            UpdateContentAccessRequest {
                expected_revision: c.policy_revision(),
                all_libraries: false,
                library_ids: vec![movie_library_id()],
            },
        )
        .await?;
    let c = access.resolve_corpus(owner).await?;
    let mut request = create_request("Private attached source");
    request.owner = CollectionOwner {
        owner_type:
            ferrex_core::api::types::collections::CollectionOwnerType::User,
        user_id: Some(owner),
        ..Default::default()
    };
    let created = repo.create_collection(request).await?;
    let id = created.summary.identity.id;
    let missing = Uuid::now_v7();
    let allowed = Uuid::now_v7();
    seed_movie(&pool, missing, Uuid::now_v7(), "Unavailable first", false)
        .await?;
    seed_movie(&pool, allowed, Uuid::now_v7(), "Available second", true)
        .await?;
    repo.manual_add_collection_items(
        id,
        manual_add_request(
            &[
                (MediaID::Movie(MovieID(missing)), Some(0)),
                (MediaID::Movie(MovieID(allowed)), Some(1)),
            ],
            None,
            None,
        ),
        Some(owner),
    )
    .await?;
    let snapshot = repo.home_source_snapshot(&c, id, Some(1)).await?.unwrap();
    assert!(!snapshot.requires_ordered_window);
    assert_eq!(snapshot.items.len(), 1);
    assert_eq!(snapshot.items[0].media_id, MediaID::Movie(MovieID(allowed)));
    assert!(snapshot.rule_hash.is_none());
    let outsider = access.resolve_corpus(other).await?;
    assert!(
        repo.home_source_snapshot(&outsider, id, None)
            .await?
            .is_none()
    );
    let hidden = repo.home_source_snapshot(&c, id, None).await?.unwrap();
    assert!(hidden.items.is_empty() && hidden.membership_fingerprint.is_none());
    sqlx::query(
        "UPDATE collection_definitions SET visibility='public' WHERE id=$1",
    )
    .bind(id.0)
    .execute(&pool)
    .await?;
    assert!(repo.home_source_snapshot(&c, id, None).await?.is_some());
    assert!(
        repo.home_source_snapshot(&outsider, id, None)
            .await?
            .is_some()
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn channel_complete_source_bounds_filter_authority_before_counting(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::types::{channels::*, content_access::UpdateContentAccessRequest},
        database::{
            repositories::{
                channels::PostgresChannelRepository,
                content_access::PostgresContentAccessRepository,
            },
            repository_ports::content_access::ContentAccessRepository,
        },
        domain::home::HomeCatalog,
    };
    let user = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,$2)")
        .bind(user)
        .bind(user.to_string())
        .execute(&pool)
        .await?;
    // One more than the complete logical ceiling; fixture generation is outside
    // the measured resolution budget and does not invoke channel authoring.
    sqlx::query(r#"WITH ids AS MATERIALIZED (SELECT uuidv7() mid,uuidv7() fid,n FROM generate_series(1,10001)n),
        files AS (INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
            SELECT fid,$1,mid,'movie','/fixture/'||fid::text,fid::text,10 FROM ids RETURNING id)
        INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id)
            SELECT mid,$1,fid,n,'Bound '||lpad(n::text,5,'0'),1 FROM ids JOIN files ON files.id=ids.fid"#).bind(movie_library_id().0).execute(&pool).await?;
    let collections = PostgresCollectionRepository::new(pool.clone());
    let mut request = create_request("Complete bound source");
    request.owner = CollectionOwner {
        owner_type:
            ferrex_core::api::types::collections::CollectionOwnerType::User,
        user_id: Some(user),
        ..Default::default()
    };
    let source = collections
        .create_collection(request)
        .await?
        .summary
        .identity
        .id;
    sqlx::query("INSERT INTO collection_manual_memberships(collection_id,item_key,media_type,media_id,position_key) SELECT $1,'movie:'||id::text,'movie',id,row_number() OVER(ORDER BY title,id) FROM movie_references WHERE library_id=$2").bind(source.0).bind(movie_library_id().0).execute(&pool).await?;
    let channels = PostgresChannelRepository::new(pool.clone());
    let preview = |collection_id| CollectionChannelPreviewRequest {
        title: "Bounded programming".into(),
        collection_id,
        policy: ChannelPolicy {
            max_entries: 1,
            ..Default::default()
        },
    };
    let started = std::time::Instant::now();
    let error = channels
        .collection_preview(user, preview(source), Some(1))
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("channel_source_too_large"),
        "{error}"
    );
    eprintln!(
        "H3B_MEASUREMENT manual_10001_overflow_ms={}",
        started.elapsed().as_millis()
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM channel_previews WHERE owner_id=$1"
        )
        .bind(user)
        .fetch_one(&pool)
        .await?,
        0
    );
    // Canonical dynamic max_items=40 is a source rule, not transport truncation:
    // stream >10k candidates while retaining a bounded working set, then prove
    // completeness for all 40 members of that rule.
    let cat = HomeCatalog::production();
    let dynamic = collections
        .create_collection(
            cat.definition("recently_added_movies")
                .unwrap()
                .copy_request(
                    user,
                    "Capped rule source".into(),
                    cat.revision(),
                )?,
        )
        .await?
        .summary
        .identity
        .id;
    let started = std::time::Instant::now();
    let complete = channels
        .collection_preview(user, preview(dynamic), Some(1))
        .await?;
    assert_eq!(
        complete.collection_source.as_ref().unwrap().logical_count,
        40
    );
    assert!(complete.collection_source.as_ref().unwrap().complete);
    eprintln!(
        "H3B_MEASUREMENT dynamic_candidates=10001 canonical_members=40 window=1 elapsed_ms={}",
        started.elapsed().as_millis()
    );
    let permitted = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Permitted','movies',ARRAY['/fixture/permitted'])").bind(permitted).execute(&pool).await?;
    let id = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,$4,10)").bind(file).bind(permitted).bind(id).bind(file.to_string()).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,10002,'Only authorized member',1)").bind(id).bind(permitted).bind(file).execute(&pool).await?;
    sqlx::query("INSERT INTO collection_manual_memberships(collection_id,item_key,media_type,media_id,position_key) VALUES($1,$2,'movie',$3,10002)").bind(source.0).bind(format!("movie:{id}")).bind(id).execute(&pool).await?;
    let access = PostgresContentAccessRepository::new(pool.clone());
    let corpus = access.resolve_corpus(user).await?;
    access
        .update_policy(
            user,
            user,
            UpdateContentAccessRequest {
                expected_revision: corpus.policy_revision(),
                all_libraries: false,
                library_ids: vec![LibraryId(permitted)],
            },
        )
        .await?;
    let permitted_preview = channels
        .collection_preview(user, preview(source), Some(1))
        .await?;
    assert_eq!(
        permitted_preview
            .collection_source
            .as_ref()
            .unwrap()
            .logical_count,
        1
    );
    assert_eq!(
        permitted_preview.entries[0].media_id,
        MediaID::Movie(MovieID(id))
    );
    assert_eq!(permitted_preview.request.library_id, LibraryId(permitted));
    Ok(())
}
