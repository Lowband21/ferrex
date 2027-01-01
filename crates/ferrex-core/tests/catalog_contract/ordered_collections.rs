use super::*;
use ferrex_core::{
    api::types::collections::*,
    database::repositories::{
        catalog::CatalogFeatures, collections::PostgresCollectionRepository,
    },
};

fn request(
    base: &OrderedCollectionPage,
    edit: OrderedCollectionEdit,
) -> EditOrderedCollection {
    EditOrderedCollection {
        operation_id: Uuid::now_v7(),
        expected_revision: base.revision,
        observation: base.observation.clone(),
        edits: vec![edit],
        keep_all: true,
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn ordered_collection_roundtrip(pool: PgPool) -> anyhow::Result<()> {
    use OrderedCollectionEdit::*;
    let music = library(&pool, LibraryFamily::Music).await;
    let other = library(&pool, LibraryFamily::Music).await;
    let owner = account(&pool, "order-owner").await;
    let listener = account(&pool, "order-reader").await;
    let user = owner.account_id();
    let song = item(&pool, music, ItemKind::Recording, "Once more").await;
    let album = item(&pool, other, ItemKind::Release, "Whole release").await;
    let studio = edition(&pool, song).await;
    rendition(&pool, song, studio, Content::Audio, &[PartId::generate()]).await;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let id = CollectionId::new();
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,kind,source,visibility,presentation) VALUES($1,$2,'Mix','user',$3,'manual','manual','private','grid')")
        .bind(id.0).bind(id.stable_key()).bind(user).execute(&pool).await?;
    let features = CatalogFeatures {
        music: true,
        ..Default::default()
    };
    let read = async || repo.ordered_page(user, id, 0, features).await;
    let write =
        async |request| repo.edit_ordered(user, id, request, features).await;
    let target = CollectionTarget::Catalog { target: song };
    let base = read().await?;
    let first = request(&base, Save { target });
    let bytes = serde_json::to_vec(&first)?;
    let saved = write(serde_json::from_slice(&bytes)?).await?;
    assert_eq!(saved.added.len(), 1);
    assert!(write(first.clone()).await?.replayed);
    assert!(write(request(&base, Save { target })).await.is_err());
    let mut changed = first;
    changed.edits = vec![Append {
        targets: vec![target],
    }];
    assert!(write(changed).await.is_err());
    let once = read().await?;
    let no_op = write(request(&once, Save { target })).await?;
    assert!(no_op.added.is_empty());
    assert_eq!(no_op.revision, once.revision);
    let again = write(request(
        &once,
        Append {
            targets: vec![target],
        },
    ))
    .await?;
    let twice = read().await?;
    assert_eq!(twice.entries.len(), 2);
    let a = saved.added[0];
    let b = again.added[0];
    assert_ne!(a, b);
    assert_eq!(twice.entries[0].id, a);
    assert_eq!(twice.entries[1].id, b);
    assert!(
        twice
            .entries
            .iter()
            .all(|e| e.target == Some(target) && e.available)
    );
    let mut move_copy = request(
        &twice,
        Move {
            entry: b,
            before: Some(a),
        },
    );
    move_copy.edits.push(Save {
        target: CollectionTarget::Catalog { target: album },
    });
    write(move_copy).await?;
    let reopened: OrderedCollectionPage =
        serde_json::from_slice(&serde_json::to_vec(&read().await?)?)?;
    assert_eq!(reopened.entries[0].id, b);
    assert_eq!(reopened.entries[1].id, a);
    assert_eq!(reopened.entries[2].title, "Whole release");
    assert!(reopened.access.is_none());
    assert_eq!(
        reopened.entries[0].catalog_kind.as_deref(),
        Some("music.recording")
    );
    assert_eq!(
        reopened.entries[2].catalog_kind.as_deref(),
        Some("music.release")
    );
    assert!(repo.collection_editable_snapshot(user, id).await.is_err());
    assert!(
        repo.ordered_page(listener.account_id(), id, 0, features)
            .await
            .is_err()
    );
    let gated = repo
        .ordered_page(user, id, 0, CatalogFeatures::default())
        .await?;
    assert!(gated.entries.iter().all(|e| e.target.is_none()
        && !e.available
        && e.catalog_kind.is_none()));
    // A queue preview refers to the exact occurrences. The same track
    // cannot steal another copy's ID or bypass a gated source.
    use ReviewedMember::{Add, Keep};
    let album_entry = reopened.entries[2].id;
    let reviewed = request(
        &reopened,
        Replace {
            members: vec![Keep(a), Add(target), Keep(b)],
        },
    );
    assert!(
        repo.edit_ordered(
            user,
            id,
            reviewed.clone(),
            CatalogFeatures::default()
        )
        .await
        .is_err()
    );
    assert!(
        write(request(
            &reopened,
            Replace {
                members: vec![Keep(b), Keep(b)]
            }
        ))
        .await
        .is_err()
    );
    assert!(
        write(request(
            &reopened,
            Replace {
                members: vec![Keep(Uuid::new_v4())]
            }
        ))
        .await
        .is_err()
    );
    assert!(
        write(request(&reopened, Replace { members: vec![] }))
            .await
            .is_err()
    );
    let mut mixed = reviewed.clone();
    mixed.operation_id = Uuid::now_v7();
    mixed.edits.push(Remove { entry: album_entry });
    assert!(write(mixed).await.is_err());
    assert_eq!(read().await?.revision, reopened.revision);
    let receipt = write(reviewed.clone()).await?;
    assert_eq!(receipt.added.len(), 1);
    assert!(write(reviewed).await?.replayed);
    assert!(
        write(request(
            &reopened,
            Replace {
                members: vec![Keep(b)]
            }
        ))
        .await
        .is_err()
    );
    let order = read().await?;
    assert_eq!(
        order.entries.iter().map(|row| row.id).collect::<Vec<_>>(),
        [a, receipt.added[0], b]
    );
    assert!(order.entries.iter().all(|e| e.target == Some(target)));
    write(request(&order, Remove { entry: b })).await?;
    let after = read().await?;
    assert_eq!(after.entries[0].id, a);
    assert_eq!(after.total, 2);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn playlist_collection_rehearsal(pool: PgPool) -> anyhow::Result<()> {
    let lib = library(&pool, LibraryFamily::Music).await;
    let owner = account(&pool, "playlist-owner").await;
    let song = item(&pool, lib, ItemKind::Recording, "One").await;
    let take = edition(&pool, song).await;
    rendition(&pool, song, take, Content::Audio, &[PartId::generate()]).await;
    let catalog = PostgresCatalogRepository::new(pool.clone());
    let page = catalog
        .playlists(
            &owner,
            lib,
            &PlaylistAction::Create {
                name: "Repeat".into(),
                items: vec![song.item, song.item],
                rule: None,
            },
        )
        .await?;
    let key = page.lists[0].key.clone();
    let original = catalog
        .playlists(
            &owner,
            lib,
            &PlaylistAction::Read {
                list: key.clone(),
                cursor: None,
            },
        )
        .await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let id = CollectionId(key.id);
    let features = CatalogFeatures {
        music: true,
        ..Default::default()
    };
    let projected = repo
        .ordered_page(owner.account_id(), id, 0, features)
        .await?;
    assert_eq!(projected.revision, key.revision as u64);
    assert_eq!(projected.access, original.lists[0].access);
    assert!(projected.access.unwrap().is_owner);
    assert!(projected.editable);
    assert_eq!(projected.library_playlist.unwrap().library, lib);
    let owned = repo
        .ordered_directory(owner.account_id(), None, features)
        .await?;
    assert!(owned.iter().any(|v| v.collection_id == id
        && v.owned == Some(true)
        && v.editable
        && v.library_playlist == Some(lib)));
    assert_eq!(projected.total, 2);
    for (entry, old) in projected.entries.iter().zip(original.entries) {
        assert_eq!(entry.id, old.id);
        assert_eq!(
            entry.target,
            Some(CollectionTarget::Catalog {
                target: old.title.target
            })
        );
    }
    assert!(
        repo.edit_ordered(
            owner.account_id(),
            id,
            request(
                &projected,
                OrderedCollectionEdit::Remove {
                    entry: Uuid::new_v4()
                }
            ),
            features
        )
        .await
        .is_err()
    );
    // The catalog remains the only writer. A saved place refers to an
    // occurrence, while an already launched group keeps its original order.
    let user = owner.account_id();
    let station = projected.access.unwrap().station;
    let first = projected.entries[0].id;
    let second = projected.entries[1].id;
    let occurrence = Uuid::now_v7();
    sqlx::query("INSERT INTO catalog_playlist_places(station,viewer,entry,media,position_ms,started_at)
        VALUES($1,$2,$3,$4,4200,now())")
        .bind(station).bind(user).bind(second).bind(song.item.0)
        .execute(&pool).await?;
    sqlx::query("INSERT INTO catalog_playlist_runs(station,starter,shared,record_listens,entries,tracks,slot,occurrence,media)
        VALUES($1,$2,true,false,ARRAY[$3,$4],ARRAY[$5,$5],2,$6,$5)")
        .bind(station).bind(user).bind(first).bind(second)
        .bind(song.item.0).bind(occurrence).execute(&pool).await?;
    let moved = catalog
        .playlists(
            &owner,
            lib,
            &PlaylistAction::Move {
                list: key,
                entry: second,
                before: Some(first),
            },
        )
        .await?;
    let after = repo.ordered_page(user, id, 0, features).await?;
    assert_eq!(after.revision, moved.lists[0].key.revision as u64);
    assert_eq!(after.entries[0].id, second);
    assert_eq!(after.entries[1].id, first);
    assert_eq!(after.access, projected.access);
    assert_ne!(after.observation, projected.observation);
    assert!(
        repo.ordered_record_history(user, id, None, features)
            .await?
    );
    assert!(
        repo.ordered_record_history(
            user,
            id,
            Some(projected.revision),
            features
        )
        .await
        .is_err()
    );
    let dest = CollectionId::new();
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id) VALUES($1,$2,'Destination','user',$3)")
        .bind(dest.0).bind(dest.stable_key()).bind(user).execute(&pool).await?;
    let empty = repo.ordered_page(user, dest, 0, features).await?;
    let stale = OrderedCollectionEdit::Copy {
        source: id,
        count: projected.total,
        observation: projected.observation,
    };
    assert!(
        repo.edit_ordered(user, dest, request(&empty, stale), features)
            .await
            .is_err()
    );
    assert_eq!(repo.ordered_page(user, dest, 0, features).await?, empty);
    // Exercise the other editor without moving the existing audience,
    // current group occurrence, independent clock or parked song.
    let appended = request(
        &after,
        OrderedCollectionEdit::Append {
            targets: vec![CollectionTarget::Catalog { target: song }],
        },
    );
    let added = repo
        .edit_ordered(user, id, appended.clone(), features)
        .await?;
    let extra = added.added[0];
    assert!(
        repo.edit_ordered(user, id, appended, features)
            .await?
            .replayed
    );
    let next = repo.ordered_page(user, id, 0, features).await?;
    assert_eq!(next.access, projected.access);
    assert_eq!(
        next.entries.iter().map(|r| r.id).collect::<Vec<_>>(),
        [second, first, extra]
    );
    let mut rearrange = request(
        &next,
        OrderedCollectionEdit::Move {
            entry: extra,
            before: Some(second),
        },
    );
    rearrange
        .edits
        .push(OrderedCollectionEdit::Remove { entry: first });
    let changed = repo.edit_ordered(user, id, rearrange, features).await?;
    let mut latest = moved.lists[0].key.clone();
    assert!(
        catalog
            .playlists(
                &owner,
                lib,
                &PlaylistAction::Move {
                    list: latest.clone(),
                    entry: second,
                    before: None,
                }
            )
            .await
            .is_err()
    );
    latest.revision = changed.revision as i64;
    let legacy = catalog
        .playlists(
            &owner,
            lib,
            &PlaylistAction::Read {
                list: latest,
                cursor: None,
            },
        )
        .await?;
    assert_eq!(
        legacy.entries.iter().map(|e| e.id).collect::<Vec<_>>(),
        [extra, second]
    );
    assert_eq!(legacy.lists[0].access, projected.access);
    let prior = repo.ordered_page(user, id, 0, features).await?;
    let library = library(&pool, LibraryFamily::Music).await;
    let other =
        item(&pool, library, ItemKind::Recording, "Foreign track").await;
    let take = edition(&pool, other).await;
    rendition(&pool, other, take, Content::Audio, &[PartId::generate()]).await;
    // Adding another readable library changes the authorization included in
    // an observation. Verify both the stale request and the foreign track
    // with a fresh observation so the second check exercises the list scope.
    let last = repo.ordered_page(user, id, 0, features).await?;
    assert_eq!(prior.entries, last.entries);
    assert_eq!(prior.revision, last.revision);
    assert_ne!(prior.observation, last.observation);
    let stale = request(
        &prior,
        OrderedCollectionEdit::Append {
            targets: vec![CollectionTarget::Catalog { target: song }],
        },
    );
    assert!(repo.edit_ordered(user, id, stale, features).await.is_err());
    let invalid = request(
        &last,
        OrderedCollectionEdit::Append {
            targets: vec![CollectionTarget::Catalog { target: other }],
        },
    );
    assert!(
        repo.edit_ordered(user, id, invalid, features)
            .await
            .is_err()
    );
    assert_eq!(repo.ordered_page(user, id, 0, features).await?, last);
    let run: (Vec<Uuid>, Uuid, bool, i64, Uuid) = sqlx::query_as(
        "SELECT r.entries,r.current_entry,r.record_listens,p.position_ms,p.entry
         FROM catalog_playlist_runs r JOIN catalog_playlist_places p USING(station)
         WHERE r.occurrence=$1 AND p.viewer=$2",
    )
    .bind(occurrence)
    .bind(user)
    .fetch_one(&pool)
    .await?;
    assert_eq!(run, (vec![first, second], second, false, 4200, second));

    // A reviewed queue is a single append, including when its second
    // copy of a recording falls after the normal edit batch boundary.
    let count = ORDERED_BATCH + 1;
    let large = request(
        &last,
        OrderedCollectionEdit::Append {
            targets: vec![CollectionTarget::Catalog { target: song }; count],
        },
    );
    let receipt = repo.edit_ordered(user, id, large, features).await?;
    assert_eq!(receipt.added.len(), count);
    let full = repo.ordered_page(user, id, 0, features).await?;
    let tail = repo.ordered_page(user, id, ORDERED_BATCH, features).await?;
    assert_eq!(full.total, count + 2);
    assert_eq!(
        tail.entries.last().unwrap().id,
        *receipt.added.last().unwrap()
    );
    repo.edit_ordered(
        user,
        id,
        request(
            &full,
            OrderedCollectionEdit::UndoAdditions {
                operation_id: receipt.operation_id,
            },
        ),
        features,
    )
    .await?;
    let last = repo.ordered_page(user, id, 0, features).await?;
    assert_eq!(
        last.entries.iter().map(|row| row.id).collect::<Vec<_>>(),
        [extra, second]
    );
    let drift = request(&last, OrderedCollectionEdit::Remove { entry: second });
    sqlx::query("CREATE OR REPLACE VIEW ferrex.playlist_collection_entries AS SELECT playlist_id AS collection_id,id,library_id,item_id,position FROM ferrex.catalog_playlist_entries WHERE position>0").execute(&pool).await?;
    assert!(repo.edit_ordered(user, id, drift, features).await.is_err());
    assert!(
        repo.ordered_page(owner.account_id(), id, 0, features)
            .await
            .is_err()
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn imported_playlist_and_public_audio_have_one_order(
    pool: PgPool,
) -> anyhow::Result<()> {
    use super::playlist_visibility::{change, permissions};
    use ferrex_core::api::types::sharing::SharingVisibility;
    let lib = library(&pool, LibraryFamily::Music).await;
    let owner = account(&pool, "source").await;
    let guest = account(&pool, "viewer").await;
    let track = item(&pool, lib, ItemKind::Recording, "Audio").await;
    let clip = item(&pool, lib, ItemKind::Recording, "Video").await;
    let audio = edition(&pool, track).await;
    let video = edition(&pool, clip).await;
    rendition(&pool, track, audio, Content::Audio, &[PartId::generate()]).await;
    rendition(
        &pool,
        clip,
        video,
        Content::AudioVideo,
        &[PartId::generate()],
    )
    .await;
    sqlx::query("UPDATE catalog_assets SET media_type='audio/flac' WHERE library_id=$1 AND content='audio'").bind(lib.0).execute(&pool).await?;
    let items = vec![track.item, clip.item, track.item];
    let imported = CollectionId::new();
    sqlx::query("INSERT INTO catalog_playlists(library_id,id,source_key,name) VALUES($1,$2,'rotation.m3u8','Rotation')")
        .bind(lib.0).bind(imported.0).execute(&pool).await?;
    for (index, target) in items.iter().enumerate() {
        sqlx::query("INSERT INTO catalog_playlist_entries(library_id,playlist_id,item_id,position) VALUES($1,$2,$3,$4)")
            .bind(lib.0).bind(imported.0).bind(target.0).bind(index as i32).execute(&pool).await?;
    }
    let features = CatalogFeatures {
        music: true,
        ..Default::default()
    };
    let repo = PostgresCollectionRepository::new(pool.clone());
    let catalog =
        PostgresCatalogRepository::new(pool.clone()).with_features(features);
    let read = repo
        .ordered_page(guest.account_id(), imported, 0, features)
        .await?;
    assert!(!read.editable);
    assert!(read.access.is_none());
    assert_eq!(read.total, 3);
    let destination = CollectionId::new();
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id) VALUES($1,$2,'Editable copy','user',$3)")
        .bind(destination.0).bind(destination.stable_key()).bind(guest.account_id()).execute(&pool).await?;
    let fresh = repo
        .ordered_page(guest.account_id(), destination, 0, features)
        .await?;
    let copy = OrderedCollectionEdit::Copy {
        source: imported,
        observation: read.observation.clone(),
        count: read.total,
    };
    let receipt = repo
        .edit_ordered(
            guest.account_id(),
            destination,
            request(&fresh, copy),
            features,
        )
        .await?;
    let saved = repo
        .ordered_page(guest.account_id(), destination, 0, features)
        .await?;
    assert_eq!(saved.total, 3);
    assert_eq!(saved.entries[0].target, saved.entries[2].target);
    assert_ne!(saved.entries[0].id, saved.entries[2].id);
    assert_ne!(saved.entries[0].id, read.entries[0].id);
    let undo = OrderedCollectionEdit::UndoAdditions {
        operation_id: receipt.operation_id,
    };
    repo.edit_ordered(
        guest.account_id(),
        destination,
        request(&saved, undo),
        features,
    )
    .await?;
    assert_eq!(
        repo.ordered_page(guest.account_id(), destination, 0, features)
            .await?
            .total,
        0
    );
    assert!(
        repo.ordered_directory(guest.account_id(), None, features)
            .await?
            .iter()
            .any(|v| v.collection_id == imported
                && v.imported
                && !v.editable
                && v.owned == Some(false))
    );
    let expected = vec![track.item.0, track.item.0];
    assert_eq!(
        catalog.music_imports(&guest, lib, Some(imported.0)).await?[0].ids,
        expected
    );
    let list = catalog
        .playlists(
            &owner,
            lib,
            &PlaylistAction::Create {
                name: "Private".into(),
                items,
                rule: None,
            },
        )
        .await?
        .lists
        .remove(0);
    let id = list.key.id;
    let author = permissions(owner.account_id(), true);
    let mut publish = change(1, SharingVisibility::Public, vec![]);
    publish.music_assistant = Some(true);
    publish.record_listens = Some(false);
    publish.channel_progress =
        Some(ferrex_core::api::types::sharing::ChannelProgress::Individual);
    catalog
        .playlist_sharing(&owner, &author, lib, id, Some(&publish))
        .await?;
    assert_eq!(
        catalog.music_imports(&guest, lib, Some(id)).await?[0].ids,
        expected
    );
    let published = repo
        .ordered_page(guest.account_id(), CollectionId(id), 0, features)
        .await?;
    assert_eq!(published.total, 3);
    let access = published.access.unwrap();
    assert_eq!(access.station, list.access.unwrap().station);
    assert!(!access.is_owner);
    assert!(!access.record_listens);
    let history = async || {
        repo.ordered_record_history(
            guest.account_id(),
            CollectionId(id),
            None,
            features,
        )
        .await
    };
    assert!(!history().await?);
    assert_eq!(
        access.progress,
        ferrex_core::api::types::sharing::ChannelProgress::Individual
    );
    catalog
        .playlist_sharing(
            &owner,
            &author,
            lib,
            id,
            Some(&change(2, SharingVisibility::Private, vec![])),
        )
        .await?;
    assert!(history().await.is_err());
    assert!(
        catalog
            .music_imports(&guest, lib, Some(id))
            .await?
            .is_empty()
    );
    assert!(
        repo.ordered_page(guest.account_id(), CollectionId(id), 0, features)
            .await
            .is_err()
    );
    assert_eq!(
        repo.ordered_page(guest.account_id(), imported, 0, features)
            .await?,
        read
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn native_video_occurrences_survive_mixed_reorder_and_stale_writes(
    pool: PgPool,
) -> anyhow::Result<()> {
    use OrderedCollectionEdit::*;
    let video = library(&pool, LibraryFamily::Movies).await;
    let music = library(&pool, LibraryFamily::Music).await;
    let album = item(&pool, music, ItemKind::Release, "Album").await;
    let account = account(&pool, "mix-owner").await.account_id();
    let media = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,'order.mkv',100)").bind(file).bind(video.0).bind(media).bind(format!("/{media}/order.mkv")).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,7001,'Film',1)").bind(media).bind(video.0).bind(file).execute(&pool).await?;
    let id = CollectionId::new();
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id) VALUES($1,$2,'Collection','user',$3)")
        .bind(id.0).bind(id.stable_key()).bind(account).execute(&pool).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let features = CatalogFeatures {
        music: true,
        ..Default::default()
    };
    let read = async || repo.ordered_page(account, id, 0, features).await;
    let write =
        async |request| repo.edit_ordered(account, id, request, features).await;
    let target = CollectionTarget::Video {
        library: video,
        media_id: ferrex_model::MediaID::Movie(media.into()),
    };
    let first = write(request(&read().await?, Save { target })).await?.added[0];
    let once = read().await?;
    assert_eq!(once.entries[0].target, Some(target));
    let append = request(
        &once,
        Append {
            targets: vec![CollectionTarget::Catalog { target: album }, target],
        },
    );
    let result = write(append).await?;
    let second = result.added[1];
    let mixed = read().await?;
    let mut move_request = request(
        &mixed,
        Move {
            entry: second,
            before: Some(first),
        },
    );
    move_request.edits.push(Remove { entry: first });
    let other = request(&mixed, Remove { entry: second });
    write(move_request).await?;
    assert!(write(other).await.is_err());
    let reordered = read().await?;
    assert_eq!(reordered.entries[0].id, second);
    assert_eq!(
        reordered.entries[1].target,
        Some(CollectionTarget::Catalog { target: album })
    );
    assert!(
        write(request(&reordered, Save { target }))
            .await?
            .added
            .is_empty()
    );
    Ok(())
}
