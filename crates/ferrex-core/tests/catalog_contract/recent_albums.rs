use super::*;
use ferrex_core::{
    api::types::{
        collections::CollectionTarget,
        home::{AlbumCollectionRequest, AlbumOrder},
    },
    database::{
        repositories::{
            catalog::CatalogFeatures, collections::PostgresCollectionRepository,
        },
        repository_ports::collections::CollectionRepository,
    },
};

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn recent_albums_are_private_live_library_sources_and_preserve_qualified_repeats(
    pool: PgPool,
) {
    let music = library(&pool, LibraryFamily::Music).await;
    let other = library(&pool, LibraryFamily::Music).await;
    let anime = library(&pool, LibraryFamily::MixedVideo).await;
    let viewer = account(&pool, "recent-album-owner").await;
    let guest = account(&pool, "recent-album-guest").await;
    let collections = PostgresCollectionRepository::new(pool.clone());
    let features = CatalogFeatures {
        music: true,
        ..Default::default()
    };
    let albums =
        PostgresCatalogRepository::new(pool.clone()).with_features(features);
    let added = AlbumCollectionRequest {
        library: music,
        order: AlbumOrder::Added,
    };
    let released = AlbumCollectionRequest {
        order: AlbumOrder::Released,
        ..added
    };
    let older = item(&pool, music, ItemKind::Release, "Older import").await;
    let later = item(&pool, music, ItemKind::Release, "Later import").await;
    let separate =
        item(&pool, other, ItemKind::Release, "Separate library").await;
    sqlx::query("UPDATE catalog_items SET created_at='2020-01-01',published_on='2007-11-20' WHERE library_id=$1 AND id=$2")
        .bind(music.0).bind(older.item.0).execute(&pool).await.unwrap();
    sqlx::query("UPDATE catalog_items SET created_at='2021-01-01',published_on='1990-03-08' WHERE library_id=$1 AND id=$2")
        .bind(music.0).bind(later.item.0).execute(&pool).await.unwrap();
    assert!(
        collections
            .album_collection(&viewer, added, CatalogFeatures::default())
            .await
            .is_err()
    );
    assert!(
        collections
            .album_collection(
                &viewer,
                AlbumCollectionRequest {
                    library: anime,
                    ..added
                },
                features
            )
            .await
            .is_err()
    );
    let first = collections
        .album_collection(&viewer, added, features)
        .await
        .unwrap();
    let again = collections
        .album_collection(&viewer, added, features)
        .await
        .unwrap();
    assert_eq!(again, first);
    let dates = collections
        .album_collection(&viewer, released, features)
        .await
        .unwrap();
    assert_ne!(first.collection_id, dates.collection_id);
    assert!(
        collections
            .ordered_page(guest.account_id(), first.collection_id, 0, features)
            .await
            .is_err()
    );
    assert!(
        collections
            .ordered_page(
                viewer.account_id(),
                first.collection_id,
                0,
                CatalogFeatures::default()
            )
            .await
            .is_err()
    );
    let home = collections
        .home_source_snapshot(&viewer, first.collection_id, Some(20))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(home.definition_revision, first.revision);
    assert!(home.requires_ordered_window);
    assert!(home.items.is_empty());
    assert!(home.rule_hash.is_some());
    assert!(
        collections
            .home_source_snapshot(&guest, first.collection_id, Some(20))
            .await
            .unwrap()
            .is_none()
    );
    let page =
        |id| collections.ordered_page(viewer.account_id(), id, 0, features);
    let ids = |rows: Vec<_>| {
        rows.into_iter()
            .map(|entry| match entry {
                Some(CollectionTarget::Catalog { target }) => target,
                _ => panic!("album row without qualified reference"),
            })
            .collect::<Vec<_>>()
    };
    let latest = page(first.collection_id).await.unwrap();
    assert_eq!(
        ids(latest.entries.into_iter().map(|e| e.target).collect()),
        [later, older]
    );
    let fresh =
        item(&pool, music, ItemKind::Release, "No known release date").await;
    let latest = page(first.collection_id).await.unwrap();
    assert_eq!(latest.revision, first.revision);
    assert_eq!(
        ids(latest.entries.into_iter().map(|e| e.target).collect()),
        [fresh, later, older]
    );
    let by_date = page(dates.collection_id).await.unwrap();
    assert_eq!(
        ids(by_date.entries.into_iter().map(|e| e.target).collect()),
        [older, later]
    );
    let wanted = [later, separate, later];
    let entries = albums.collection_window(&viewer, &wanted).await.unwrap();
    assert_eq!(
        entries.into_iter().map(|v| v.target).collect::<Vec<_>>(),
        wanted
    );
    assert!(
        albums
            .collection_window(&viewer, &[later; 41])
            .await
            .is_err()
    );
    let missing = ItemRef {
        item: ItemId::generate(),
        library: music,
    };
    assert!(
        albums
            .collection_window(&viewer, &[later, missing])
            .await
            .is_err()
    );
    let no_music = PostgresCatalogRepository::new(pool)
        .with_features(CatalogFeatures::default());
    assert!(no_music.collection_window(&viewer, &wanted).await.is_err());
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_skips_an_unavailable_page_and_keeps_distinct_positions(
    pool: PgPool,
) -> anyhow::Result<()> {
    use ferrex_core::api::types::collections::{CollectionId, ORDERED_PAGE};
    let music = library(&pool, LibraryFamily::Music).await;
    let viewer = account(&pool, "home-order-owner").await;
    let guest = account(&pool, "home-order-guest").await;
    let song =
        item(&pool, music, ItemKind::Release, "After an offline disc").await;
    let features = CatalogFeatures {
        music: true,
        ..Default::default()
    };
    let repo = PostgresCollectionRepository::new(pool.clone());
    let id = CollectionId::new();
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,kind,source,visibility,presentation)
        VALUES($1,$2,'Mix','user',$3,'manual','manual','private','grid')")
        .bind(id.0).bind(id.stable_key()).bind(viewer.account_id()).execute(&pool).await?;
    sqlx::query("INSERT INTO collection_occurrences(collection_id,id,library_id,kind,target_id,position_key,added_by)
        SELECT $1, uuidv7(), $2, 'catalog', CASE WHEN n<=$3 THEN uuidv7() ELSE $4 END, n, $5
        FROM generate_series(1,$3::int+3) n")
        .bind(id.0).bind(music.0).bind(ORDERED_PAGE as i32)
        .bind(song.item.0).bind(viewer.account_id()).execute(&pool).await?;
    let page = repo
        .ordered_page(viewer.account_id(), id, 0, features)
        .await?;
    assert_eq!(page.total, ORDERED_PAGE + 3);
    assert!(page.entries.iter().all(|e| !e.available));
    let window =
        |who, rev, flags| repo.ordered_home_window(who, id, rev, flags, 2);
    let found = window(viewer.account_id(), page.revision, features).await?;
    assert_eq!(
        found,
        vec![
            (
                CollectionTarget::Catalog { target: song },
                "After an offline disc".to_string()
            );
            2
        ]
    );
    assert!(
        window(viewer.account_id(), page.revision + 1, features)
            .await
            .is_err()
    );
    assert!(
        window(guest.account_id(), page.revision, features)
            .await
            .is_err()
    );
    assert!(
        window(
            viewer.account_id(),
            page.revision,
            CatalogFeatures::default()
        )
        .await?
        .is_empty()
    );
    Ok(())
}
