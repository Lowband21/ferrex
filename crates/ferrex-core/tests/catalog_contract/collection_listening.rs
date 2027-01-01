use super::*;
use ferrex_core::{
    api::types::collections::*,
    database::repositories::{
        catalog::CatalogFeatures, collections::PostgresCollectionRepository,
    },
};

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn scoped_public_audio_requires_a_current_explicit_preview(
    pool: PgPool,
) -> anyhow::Result<()> {
    let shelf = library(&pool, LibraryFamily::Music).await;
    let other = library(&pool, LibraryFamily::Music).await;
    let song = item(&pool, shelf, ItemKind::Recording, "Repeat").await;
    let album = item(&pool, shelf, ItemKind::Release, "Release").await;
    let clip = item(&pool, shelf, ItemKind::Recording, "Video").await;
    let secret = item(&pool, other, ItemKind::Recording, "Other").await;
    for track in [song, secret, clip] {
        let take = edition(&pool, track).await;
        rendition(
            &pool,
            track,
            take,
            if track == clip {
                Content::AudioVideo
            } else {
                Content::Audio
            },
            &[PartId::generate()],
        )
        .await;
    }
    sqlx::query("UPDATE catalog_assets SET media_type='audio/flac' WHERE content='audio'").execute(&pool).await?;
    sqlx::query("INSERT INTO catalog_placements(library_id,parent_id,child_id,scheme,position)
        VALUES($1,$2,$3,'album',0)").bind(shelf.0).bind(album.item.0).bind(song.item.0).execute(&pool).await?;
    sqlx::query("INSERT INTO catalog_media_notes(library_id,item_id,notes,search_text)
        VALUES($1,$2,$3,'track')").bind(shelf.0).bind(song.item.0)
        .bind(serde_json::json!({"music":{"artists":["Artist"],"album":"Release","duration_ms":125000}}))
        .execute(&pool).await?;
    let owner = account(&pool, "editor").await;
    let reader = account(&pool, "listener").await;
    let account = owner.account_id();
    let id = CollectionId::new();
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,kind,source,visibility,presentation) VALUES($1,$2,'Shared music','user',$3,'manual','manual','private','grid')")
        .bind(id.0).bind(id.stable_key()).bind(account).execute(&pool).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let features = CatalogFeatures {
        music: true,
        ..Default::default()
    };
    let catalog =
        PostgresCatalogRepository::new(pool.clone()).with_features(features);
    let page = repo.ordered_page(account, id, 0, features).await?;
    let targets = [song, secret, album, clip]
        .into_iter()
        .chain(std::iter::repeat_n(song, 40))
        .map(|target| CollectionTarget::Catalog { target })
        .collect();
    repo.edit_ordered(
        account,
        id,
        EditOrderedCollection {
            operation_id: Uuid::new_v4(),
            expected_revision: page.revision,
            observation: page.observation,
            edits: vec![OrderedCollectionEdit::Append { targets }],
            keep_all: true,
        },
        features,
    )
    .await?;
    let list = repo.ordered_page(account, id, 0, features).await?;
    let track = list.entries.first().unwrap().music.as_ref().unwrap();
    assert_eq!(track.artist.as_deref(), Some("Artist"));
    assert_eq!(track.album.as_deref(), Some("Release"));
    assert_eq!(track.duration_ms, Some(125000));
    assert_eq!(list.entries.last().unwrap().music.as_ref(), Some(track));
    let inspect = async || {
        repo.listening(&owner, id, CollectionListeningAction::Inspect, true)
            .await
    };
    let plan = |v: &ListeningPreview| CollectionListeningAction::Update {
        operation_id: Uuid::new_v4(),
        revision: v.revision,
        digest: v.digest.clone(),
        libraries: vec![shelf],
        record_listens: false,
    };
    let preview = inspect().await?;
    assert!(!preview.public);
    assert!(!list.shared_source);
    assert!(
        repo.listening(&owner, id, plan(&preview), true)
            .await
            .is_err()
    );
    sqlx::query("UPDATE collection_definitions SET visibility='public',revision=revision+1 WHERE id=$1")
        .bind(id.0).execute(&pool).await?;
    let current = inspect().await?;
    assert!(current.public);
    assert!(
        repo.ordered_page(account, id, 0, features)
            .await?
            .shared_source
    );
    let authorized = repo
        .ordered_page(reader.account_id(), id, 0, features)
        .await?;
    assert!(authorized.shared_source && !authorized.editable);
    assert_eq!(current.entries, 44);
    assert_eq!(current.projections.len(), 2);
    assert!(current.projections.iter().all(|p| !p.enabled));
    let first = current
        .projections
        .iter()
        .find(|p| p.library == shelf)
        .unwrap();
    assert_eq!(
        (first.tracks, first.included, first.titles.len()),
        (42, 42, 40)
    );
    let tail = repo
        .listening(
            &owner,
            id,
            CollectionListeningAction::Page {
                library: shelf,
                offset: 40,
                revision: current.revision,
                digest: current.digest.clone(),
            },
            true,
        )
        .await?;
    assert_eq!(
        tail.projections
            .iter()
            .find(|p| p.library == shelf)
            .unwrap()
            .titles,
        ["Repeat", "Repeat"]
    );
    assert!(
        repo.listening(&reader, id, CollectionListeningAction::Inspect, true)
            .await
            .is_err()
    );
    assert!(
        repo.listening(&owner, id, plan(&preview), true)
            .await
            .is_err()
    );
    assert!(
        repo.listening(&owner, id, plan(&current), false)
            .await
            .is_err()
    );
    assert!(
        catalog
            .music_imports(&reader, shelf, Some(id.0))
            .await?
            .is_empty()
    );
    // A scan between preview and confirmation changes the expansion while
    // the collection revision itself stays fixed.
    sqlx::query("DELETE FROM catalog_placements WHERE parent_id=$1")
        .bind(album.item.0)
        .execute(&pool)
        .await?;
    assert!(
        repo.listening(&owner, id, plan(&current), true)
            .await
            .is_err()
    );
    let snapshot = inspect().await?;
    let change = plan(&snapshot);
    let saved = repo.listening(&owner, id, change.clone(), true).await?;
    assert!(!saved.record_listens);
    assert_eq!(repo.listening(&owner, id, change, true).await?, saved);
    assert!(
        repo.listening(&owner, id, plan(&snapshot), true)
            .await
            .is_err()
    );
    assert!(
        !repo
            .ordered_page(reader.account_id(), id, 0, features)
            .await?
            .record_listens
    );
    let public = catalog.music_imports(&reader, shelf, Some(id.0)).await?;
    assert_eq!(public.len(), 1);
    assert_eq!(public[0].ids, vec![song.item.0; 41]);
    let revision = public[0].revision;
    assert!(
        catalog
            .music_list_available(&reader, shelf, id.0, revision)
            .await?
    );
    assert!(
        !catalog
            .music_list_available(&reader, other, id.0, revision)
            .await?
    );
    assert!(
        catalog
            .music_imports(&reader, other, Some(id.0))
            .await?
            .is_empty()
    );
    for (off, on) in [
        ("visibility='private'", "visibility='public'"),
        ("archived_at=now()", "archived_at=NULL"),
    ] {
        sqlx::query(&format!(
            "UPDATE collection_definitions SET {off} WHERE id=$1"
        ))
        .bind(id.0)
        .execute(&pool)
        .await?;
        assert!(
            !catalog
                .music_list_available(&reader, shelf, id.0, revision)
                .await?
        );
        sqlx::query(&format!(
            "UPDATE collection_definitions SET {on} WHERE id=$1"
        ))
        .bind(id.0)
        .execute(&pool)
        .await?;
        assert!(
            catalog
                .music_imports(&reader, shelf, Some(id.0))
                .await?
                .is_empty()
        );
        let again = inspect().await?;
        assert!(!again.record_listens);
        assert!(again.projections.iter().all(|p| !p.enabled));
        repo.listening(&owner, id, plan(&again), true).await?;
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn playlist_cards_follow_readers_before_counting_or_loading_covers(
    pool: PgPool,
) -> anyhow::Result<()> {
    let shelf = library(&pool, LibraryFamily::Music).await;
    let other = library(&pool, LibraryFamily::Music).await;
    let song = item(&pool, shelf, ItemKind::Recording, "Echo").await;
    let hidden = item(&pool, other, ItemKind::Recording, "First").await;
    for (i, ms) in [(song, 76000), (hidden, 98000)] {
        let e = edition(&pool, i).await;
        rendition(&pool, i, e, Content::Audio, &[PartId::generate()]).await;
        sqlx::query("INSERT INTO catalog_media_notes(library_id,item_id,notes,search_text) VALUES($1,$2,$3,'sample')")
            .bind(i.library.0).bind(i.item.0)
            .bind(serde_json::json!({"music":{"artists":["Artist"],"duration_ms":ms}})).execute(&pool).await?;
    }
    let owner = account(&pool, "author").await.account_id();
    let guest = account(&pool, "guest").await.account_id();
    sqlx::query("WITH policy AS(UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1)
        INSERT INTO account_library_grants(account_id,library_id) VALUES ($1,$2)")
        .bind(guest).bind(shelf.0).execute(&pool).await?;
    let id = CollectionId::new();
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,kind,source,visibility,presentation,duplicate_policy)
        VALUES($1,$2,'Tape','user',$3,'manual','manual','public','playlist','keep_all')")
        .bind(id.0).bind(id.stable_key()).bind(owner).execute(&pool).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let features = CatalogFeatures {
        music: true,
        ..Default::default()
    };
    let page = repo.ordered_page(owner, id, 0, features).await?;
    let targets = [hidden, song, song]
        .into_iter()
        .map(|target| CollectionTarget::Catalog { target })
        .collect();
    repo.edit_ordered(
        owner,
        id,
        EditOrderedCollection {
            operation_id: Uuid::new_v4(),
            expected_revision: page.revision,
            observation: page.observation,
            edits: vec![OrderedCollectionEdit::Append { targets }],
            keep_all: true,
        },
        features,
    )
    .await?;
    assert!(
        repo.ordered_directory(owner, None, features)
            .await?
            .iter()
            .all(|s| s.card.is_none())
    );
    for (who, ms) in [(guest, 152000), (owner, 250000)] {
        let viewer = repo.ordered_page(who, id, 0, features).await?;
        let card = repo
            .ordered_directory_page(who, None, features, true)
            .await?
            .into_iter()
            .find(|s| s.collection_id == id)
            .unwrap()
            .card
            .unwrap();
        assert_eq!(card.total, viewer.total);
        assert_eq!(card.duration_ms, Some(ms));
        assert_eq!(card.lead.as_ref(), viewer.entries.first());
    }
    let disabled = repo
        .ordered_directory_page(guest, None, Default::default(), true)
        .await?;
    assert!(disabled.iter().all(|s| s.card.is_none()));
    Ok(())
}
