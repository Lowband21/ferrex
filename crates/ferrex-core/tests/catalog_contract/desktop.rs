//! The same account and revision checks apply to the shelf, detail and editor.
use super::*;
use ferrex_core::database::repositories::{
    artwork::PostgresArtworkRepository, catalog::CatalogFeatures,
};
use serde_json::json;

async fn published(
    pool: &PgPool,
    target: ItemRef,
    content: Content,
    notes: serde_json::Value,
) {
    let version = edition(pool, target).await;
    let take =
        rendition(pool, target, version, content, &[PartId::generate()]).await;
    sqlx::query("INSERT INTO catalog_local_bindings(library_id,asset_id,item_id,metadata_key)
        SELECT library_id,asset_id,$3,'fixture' FROM catalog_parts WHERE library_id=$1 AND rendition_id=$2")
        .bind(target.library.0).bind(take.0).bind(target.item.0).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO catalog_media_notes(library_id,item_id,notes,search_text) VALUES($1,$2,$3,'')")
        .bind(target.library.0).bind(target.item.0).bind(notes).execute(pool).await.unwrap();
}

async fn connect(
    pool: &PgPool,
    parent: ItemRef,
    child: ItemRef,
    scheme: &str,
    position: i32,
) {
    sqlx::query("INSERT INTO catalog_placements(library_id,parent_id,child_id,scheme,position,local_sort)
        VALUES($1,$2,$3,$4,$5,$6)")
        .bind(parent.library.0).bind(parent.item.0).bind(child.item.0)
        .bind(scheme).bind(position).bind(format!("{position:05}")).execute(pool).await.unwrap();
}

async fn cover(
    repo: &PostgresCatalogRepository,
    reader: &AuthorizedCorpus,
    target: ItemRef,
) -> ArtworkRequest {
    let detail = repo.detail(reader, target).await.unwrap();
    ArtworkRequest {
        target,
        revision: detail.summary.cover_revision.unwrap(),
        slot: ArtSlot::Cover,
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn album_choices_bind_the_image_to_the_library_and_restore_the_current_tracks(
    pool: PgPool,
) {
    let lib = library(&pool, LibraryFamily::Music).await;
    let manager = account(&pool, "collector").await;
    let another = account(&pool, "reader").await;
    let album = item(&pool, lib, ItemKind::Release, "Seaside").await;
    let artist = item(&pool, lib, ItemKind::Artist, "Clouds").await;
    for (subject, key) in [(album, "a"), (artist, "b")] {
        sqlx::query("INSERT INTO catalog_groups(library_id,item_id,group_key) VALUES($1,$2,$3)")
            .bind(lib.0).bind(subject.item.0).bind(key.repeat(64)).execute(&pool).await.unwrap();
    }
    let a = item(&pool, lib, ItemKind::Recording, "Drift").await;
    let b = item(&pool, lib, ItemKind::Recording, "Fog").await;
    let c = item(&pool, lib, ItemKind::Recording, "Rays").await;
    for (position, target) in [a, b, c].into_iter().enumerate() {
        let tags = json!({"music":{"artists":["Clouds","A, B"],"genres":["Jazz"],"track":position+1,
            "disc":1+position/2,"album":"Seaside","duration_ms":42000}});
        published(&pool, target, Content::Audio, tags).await;
        connect(&pool, album, target, "album", position as i32).await;
        if position < 2 {
            sqlx::query("INSERT INTO catalog_artwork
                (library_id,item_id,slot,revision,provenance,fingerprint,jpeg,width,height)
                VALUES($1,$2,'cover',1,'embedded',$3,$4,100,100)")
                .bind(lib.0).bind(target.item.0).bind(format!("picture-{position}")).bind(vec![position as u8])
                .execute(&pool).await.unwrap();
        }
    }
    connect(&pool, artist, album, "albums", 0).await;
    sqlx::query("UPDATE catalog_groups SET needs_summary=false WHERE library_id=$1 AND item_id=$2")
        .bind(lib.0).bind(album.item.0).execute(&pool).await.unwrap();
    let repo = PostgresCatalogRepository::new(pool.clone());
    let detail = repo.detail(&manager, album).await.unwrap();
    let totals = detail.overview.unwrap();
    assert_eq!(totals.parents.len(), 1);
    assert_eq!(totals.parents[0].target, artist);
    // Identically titled releases must never steal a track's parent link.
    let other_edition = item(&pool, lib, ItemKind::Release, "Seaside").await;
    let song = repo.detail(&manager, a).await.unwrap();
    let mut guide = song.overview.unwrap();
    assert!(guide.valid_for(&song.summary, &song.orderings));
    assert_eq!(guide.parents.len(), 1);
    assert_eq!(guide.parents[0].target, album);
    assert_ne!(guide.parents[0].target, other_edition);
    guide.parents.push(guide.parents[0].clone());
    assert!(!guide.valid_for(&song.summary, &song.orderings));
    guide.parents.pop();
    guide.parents[0].target.library = LibraryId::new();
    assert!(!guide.valid_for(&song.summary, &song.orderings));
    assert_eq!(
        (totals.tracks, totals.discs, totals.duration_ms),
        (3, 2, Some(126_000))
    );
    let page = repo
        .children(
            &manager,
            &ChildrenRequest {
                parent: album,
                scheme: "album".into(),
                limit: 3,
                cursor: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(page.cards.len(), 3);
    assert_eq!(page.cards[2].track, Some(3));
    assert_eq!(page.cards[2].disc, Some(2));
    assert_eq!(page.cards[1].duration_ms, Some(42_000));
    assert_eq!(page.cards[0].artist.as_deref(), Some("Clouds, A, B"));
    assert_eq!(page.cards[0].genres, ["Jazz"]);
    let request = MusicCoverRequest {
        target: album,
        revision: detail.summary.revision,
        expected: discovery(&manager, lib).expected,
        action: MusicCoverAction::Inspect,
    };
    let options = repo.music_covers(&manager, &request, false).await.unwrap();
    assert_eq!(options.source, MusicCoverSource::Library);
    assert_eq!(options.candidates.len(), 1);
    assert_eq!(options.candidates[0].target, b);
    assert!(
        repo.clone()
            .with_features(CatalogFeatures::default())
            .music_covers(&manager, &request, false)
            .await
            .is_err()
    );
    let before = cover(&repo, &manager, album).await;
    let wrong = MusicCoverRequest {
        action: MusicCoverAction::Member {
            item: c.item,
            revision: 1,
        },
        ..request.clone()
    };
    assert!(repo.music_covers(&manager, &wrong, false).await.is_err());
    let choose = MusicCoverRequest {
        action: MusicCoverAction::Member {
            item: b.item,
            revision: 1,
        },
        ..request.clone()
    };
    let pinned = repo.music_covers(&manager, &choose, false).await.unwrap();
    assert!(matches!(
        repo.music_covers(&manager, &choose, false).await,
        Err(MediaError::Conflict(_))
    ));
    assert_eq!(pinned.source, MusicCoverSource::Manual);
    assert!(repo.artwork(&another, &before).await.is_err());
    for target in [artist, album, c] {
        let now = cover(&repo, &another, target).await;
        assert_eq!(repo.artwork(&another, &now).await.unwrap(), [1]);
    }
    let upload = Uuid::new_v4();
    PostgresArtworkRepository::new(pool.clone())
        .stage(
            manager.account_id(),
            upload,
            &"3".repeat(64),
            &"4".repeat(64),
            vec![2],
            120,
            120,
        )
        .await
        .unwrap();
    let save = MusicCoverRequest {
        action: MusicCoverAction::Upload { upload },
        revision: pinned.revision,
        ..request.clone()
    };
    let wrong = MusicCoverRequest {
        expected: discovery(&another, lib).expected,
        ..save.clone()
    };
    assert!(repo.music_covers(&another, &wrong, false).await.is_err());
    let custom = repo.music_covers(&manager, &save, false).await.unwrap();
    let custom_cover = cover(&repo, &manager, album).await;
    assert_eq!(repo.artwork(&manager, &custom_cover).await.unwrap(), [2]);
    sqlx::query("UPDATE catalog_artwork SET jpeg=$3,fingerprint='fresh',revision=revision+1
        WHERE library_id=$1 AND item_id=$2 AND slot='cover'")
        .bind(lib.0).bind(a.item.0).bind(vec![3u8]).execute(&pool).await.unwrap();
    sqlx::query("UPDATE catalog_groups SET needs_summary=false WHERE library_id=$1 AND item_id=$2")
        .bind(lib.0).bind(album.item.0).execute(&pool).await.unwrap();
    assert_eq!(repo.artwork(&manager, &custom_cover).await.unwrap(), [2]);
    let clear = MusicCoverRequest {
        action: MusicCoverAction::Automatic,
        revision: custom.revision,
        ..request
    };
    let auto = repo.music_covers(&manager, &clear, false).await.unwrap();
    assert_eq!(auto.source, MusicCoverSource::Library);
    assert!(repo.artwork(&another, &custom_cover).await.is_err());
    for target in [artist, album, c] {
        let now = cover(&repo, &another, target).await;
        assert_eq!(repo.artwork(&another, &now).await.unwrap(), [3]);
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn story_resume_keeps_the_actual_cut_and_a_separate_viewer_clock(
    pool: PgPool,
) {
    let lib = library(&pool, LibraryFamily::MixedVideo).await;
    let viewer = account(&pool, "watching").await;
    let other = account(&pool, "other").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let show = item(&pool, lib, ItemKind::Series, "Cliff").await;
    let season = item(&pool, lib, ItemKind::Season, "Season 2").await;
    let first = item(&pool, lib, ItemKind::Episode, "Launch").await;
    let old = item(&pool, lib, ItemKind::Episode, "Return").await;
    let preferred = item(&pool, lib, ItemKind::Episode, "Return HD").await;
    let film = item(&pool, lib, ItemKind::Movie, "The Island").await;
    connect(&pool, show, season, "season", 0).await;
    for (n, entry) in [first, old, preferred].into_iter().enumerate() {
        let number = if n == 0 { "1" } else { "2" };
        published(&pool,entry,Content::AudioVideo,json!({"anime":{
            "series":"Cliff","season":2,"episode":number,"episode_key":format!("cliff-{number}"),
            "preferred_cut":entry==preferred,"synopsis":"A surprise."
        }})).await;
        connect(&pool, season, entry, "episode", n as i32).await;
        connect(&pool, show, entry, "story", n as i32).await;
    }
    sqlx::query("INSERT INTO catalog_artwork(library_id,item_id,slot,revision,provenance,fingerprint,jpeg,width,height)
        VALUES($1,$2,'thumbnail',1,'sidecar','return-frame',$3,640,360)")
        .bind(lib.0).bind(preferred.item.0).bind(vec![1u8]).execute(&pool).await.unwrap();
    published(&pool, film, Content::AudioVideo, json!({"anime":{}})).await;
    connect(&pool, show, film, "story", 3).await;
    sqlx::query("INSERT INTO catalog_viewers(account_id,library_id,item_id,finished,last_play,position_ms)
        VALUES ($1,$2,$3,true,now()-interval '1 day',NULL),($1,$2,$4,false,now(),7100)")
        .bind(viewer.account_id()).bind(lib.0).bind(first.item.0).bind(old.item.0).execute(&pool).await.unwrap();
    let episode = repo.detail(&viewer, first).await.unwrap().overview.unwrap();
    assert_eq!(
        episode.parents.iter().map(|r| r.target).collect::<Vec<_>>(),
        vec![show, season]
    );
    let start = episode.episode_order.as_ref().unwrap();
    assert_eq!(
        (start.parent, start.scheme.as_str(), start.position),
        (show.item, "story", 0)
    );
    let place = episode.siblings.expect("episode with a season");
    assert_eq!((place.parent, place.position), (season.item, 0));
    let alternate = repo.detail(&viewer, old).await.unwrap().overview.unwrap();
    assert!(
        alternate.siblings.is_none(),
        "the alternate cut has no separate slot"
    );
    assert!(alternate.episode_order.is_none());
    assert!(alternate.parents.iter().any(|p| p.target == season));
    let main = repo
        .detail(&viewer, preferred)
        .await
        .unwrap()
        .overview
        .unwrap();
    assert_eq!(main.siblings.unwrap().position, 2);
    let owner = repo
        .detail(&viewer, season)
        .await
        .unwrap()
        .overview
        .unwrap();
    assert_eq!(owner.parents[0].target, show);
    let details = repo.detail(&viewer, show).await.unwrap().overview.unwrap();
    assert_eq!(
        (
            details.episodes,
            details.films,
            details.seasons,
            details.watched
        ),
        (2, 1, 1, 1)
    );
    let next = details.following.unwrap();
    assert_eq!(next.item, preferred.item);
    assert_eq!(next.position, 2);
    assert_eq!(next.resume_cut, Some(old.item));
    assert_eq!(next.title.as_deref(), Some("Return"));
    assert_eq!(next.position_ms, Some(7100));
    assert_eq!(next.season_item, Some(season.item));
    let theirs = repo.detail(&other, show).await.unwrap().overview.unwrap();
    assert_eq!(theirs.following.unwrap().item, first.item);
    assert_eq!(theirs.watched, 0);
    sqlx::query("INSERT INTO catalog_viewers(account_id,library_id,item_id,hide_episode_titles)
                 VALUES($1,$2,$3,true)")
        .bind(viewer.account_id()).bind(lib.0).bind(show.item.0).execute(&pool).await.unwrap();
    for subject in [show, season] {
        let masked = repo
            .detail(&viewer, subject)
            .await
            .unwrap()
            .overview
            .unwrap();
        let next = masked.following.unwrap();
        assert_eq!(next.title, None);
        assert_eq!(next.position_ms, Some(7100));
        assert_eq!(next.resume_cut, Some(old.item));
    }
    let theirs = repo.detail(&other, show).await.unwrap().overview.unwrap();
    assert_eq!(theirs.following.unwrap().title.as_deref(), Some("Launch"));
    let rows = repo
        .children(
            &viewer,
            &ChildrenRequest {
                parent: show,
                scheme: "story".into(),
                limit: 4,
                cursor: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(rows.cards.len(), 3);
    assert!(rows.cards[0].finished);
    assert_eq!(rows.cards[1].position_ms, None);
    assert!(rows.cards[1].still.is_none());
    let image = ArtworkRequest {
        target: preferred,
        slot: ArtSlot::Thumbnail,
        revision: 1,
    };
    assert!(repo.artwork(&viewer, &image).await.is_err());
    assert_eq!(repo.artwork(&other, &image).await.unwrap(), vec![1u8]);
    assert_eq!(rows.cards[1].duration_ms, Some(42000));
    let observing = repo
        .discover(&viewer, &discovery(&viewer, lib))
        .await
        .unwrap();
    assert_eq!(
        observing
            .iter()
            .find(|r| r.entry.target == old)
            .unwrap()
            .card
            .as_ref()
            .unwrap()
            .position_ms,
        Some(7100)
    );
    sqlx::query("UPDATE catalog_viewers SET plays=1,finished=false,position_ms=NULL WHERE account_id=$1 AND item_id=$2")
        .bind(viewer.account_id()).bind(old.item.0).execute(&pool).await.unwrap();
    let after = repo.detail(&viewer, show).await.unwrap().overview.unwrap();
    assert_eq!(after.watched, 2);
    let rows = repo
        .children(
            &viewer,
            &ChildrenRequest {
                parent: show,
                scheme: "story".into(),
                limit: 4,
                cursor: None,
            },
        )
        .await
        .unwrap();
    assert!(rows.cards[1].finished);
    assert_eq!(
        rows.cards[1].still.as_ref().unwrap().slot,
        ArtSlot::Thumbnail
    );
    assert_eq!(repo.artwork(&viewer, &image).await.unwrap(), vec![1u8]);
    assert_eq!(rows.cards[1].plays, 1);
    let next = after.following.unwrap();
    assert_eq!(next.item, film.item);
    assert_eq!(next.title.as_deref(), Some("The Island"));
    assert!(next.film);
    // Direct opens must use the reader's order, including a different
    // position for the same cut. Approval of a show never identifies a
    // second series placement by coincidence.
    connect(&pool, show, preferred, "broadcast", 0).await;
    connect(&pool, show, first, "broadcast", 1).await;
    sqlx::query(
        "INSERT INTO catalog_viewers(account_id,library_id,item_id,watch_order)
         VALUES($1,$2,$3,'broadcast') ON CONFLICT(account_id,library_id,item_id)
         DO UPDATE SET watch_order=excluded.watch_order",
    )
    .bind(viewer.account_id())
    .bind(lib.0)
    .bind(show.item.0)
    .execute(&pool)
    .await
    .unwrap();
    let mut personal = repo.detail(&viewer, first).await.unwrap();
    let overview = personal.overview.as_mut().unwrap();
    assert!(overview.valid_for(&personal.summary, &personal.orderings));
    let anchor = overview.episode_order.as_mut().unwrap();
    assert_eq!((anchor.scheme.as_str(), anchor.position), ("broadcast", 1));
    anchor.parent = season.item;
    assert!(!overview.valid_for(&personal.summary, &personal.orderings));
    let theirs = repo
        .detail(&other, first)
        .await
        .unwrap()
        .overview
        .unwrap()
        .episode_order
        .unwrap();
    assert_eq!((theirs.scheme.as_str(), theirs.position), ("story", 0));
    let repeat = item(&pool, lib, ItemKind::Series, "Another show").await;
    connect(&pool, repeat, first, "story", 0).await;
    let unclear = repo.detail(&viewer, first).await.unwrap().overview.unwrap();
    assert!(unclear.episode_order.is_none());
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn artwork_filter_follows_an_album_cover_across_choose_and_restore(
    pool: PgPool,
) {
    let lib = library(&pool, LibraryFamily::Music).await;
    let reader = account(&pool, "collector").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let album = item(&pool, lib, ItemKind::Release, "Rivers").await;
    sqlx::query("INSERT INTO catalog_groups(library_id,item_id,group_key) VALUES($1,$2,$3)")
        .bind(lib.0).bind(album.item.0).bind("9".repeat(64)).execute(&pool).await.unwrap();
    let song = item(&pool, lib, ItemKind::Recording, "Brook").await;
    published(
        &pool,
        song,
        Content::Audio,
        json!({"music":{"album":"Rivers","artists":["East"],"track":1}}),
    )
    .await;
    connect(&pool, album, song, "album", 0).await;
    sqlx::query("UPDATE catalog_groups SET needs_summary=false WHERE library_id=$1 AND item_id=$2")
        .bind(lib.0).bind(album.item.0).execute(&pool).await.unwrap();
    let request = MusicCoverRequest {
        target: album,
        revision: repo.detail(&reader, album).await.unwrap().summary.revision,
        expected: discovery(&reader, lib).expected,
        action: MusicCoverAction::Inspect,
    };
    let options = repo.music_covers(&reader, &request, true).await.unwrap();
    assert_eq!(options.source, MusicCoverSource::Missing);
    assert_eq!(options.hint, Some(MusicCoverHint::AwaitScan));
    let look = |label: &str| {
        let q = CatalogGridQuery {
            view: "albums".into(),
            query: String::new(),
            sort: "title".into(),
            descending: false,
            filters: vec![("artwork".to_owned(), label.to_owned())],
            activity: None,
            offset: 0,
            limit: 50,
            revision: None,
            viewer_revision: None,
        };
        let (repo, reader) = (&repo, &reader);
        async move {
            let pair = repo
                .grid(
                    reader,
                    &GridRequest {
                        library: lib,
                        query: q,
                    },
                )
                .await
                .unwrap();
            pair.grid.total
        }
    };
    assert_eq!((look("missing").await, look("present").await), (1, 0));

    let upload = Uuid::new_v4();
    PostgresArtworkRepository::new(pool.clone())
        .stage(
            reader.account_id(),
            upload,
            &"4".repeat(64),
            &"5".repeat(64),
            vec![2],
            120,
            120,
        )
        .await
        .unwrap();
    let pin = repo
        .music_covers(
            &reader,
            &MusicCoverRequest {
                action: MusicCoverAction::Upload { upload },
                ..request.clone()
            },
            true,
        )
        .await
        .unwrap();
    assert_eq!(pin.source, MusicCoverSource::Manual);
    assert_eq!((look("missing").await, look("present").await), (0, 1));
    let restored = repo
        .music_covers(
            &reader,
            &MusicCoverRequest {
                action: MusicCoverAction::Automatic,
                revision: pin.revision,
                ..request
            },
            true,
        )
        .await
        .unwrap();
    assert_eq!(restored.source, MusicCoverSource::Missing);
    assert_eq!((look("missing").await, look("present").await), (1, 0));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn home_offers_loose_songs_and_videos_to_capable_players(pool: PgPool) {
    let lib = library(&pool, LibraryFamily::Music).await;
    let other = library(&pool, LibraryFamily::Music).await;
    let me = account(&pool, "music-home").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let album = item(&pool, lib, ItemKind::Release, "Night").await;
    let track = item(&pool, lib, ItemKind::Recording, "On an album").await;
    let single = item(&pool, lib, ItemKind::Recording, "Outside").await;
    let video = item(&pool, lib, ItemKind::Recording, "A video").await;
    let foreign =
        item(&pool, other, ItemKind::Recording, "Another library").await;
    for target in [single, track, foreign] {
        published(
            &pool,
            target,
            Content::Audio,
            json!({"music":{"artists":["Harbor"]}}),
        )
        .await;
    }
    published(
        &pool,
        video,
        Content::AudioVideo,
        json!({"music":{"video":true,"artists":["Harbor"]}}),
    )
    .await;
    connect(&pool, album, track, "album", 0).await;
    connect(&pool, album, video, "videos", 0).await;
    // A missing file must not hide the playable song behind it.
    for i in 0..12 {
        item(&pool, lib, ItemKind::Recording, &format!("Unavailable {i}"))
            .await;
    }
    let mut request = discovery(&me, lib);
    let legacy = repo.discover(&me, &request).await.unwrap();
    assert_eq!(legacy.len(), 1);
    assert_eq!(legacy[0].section, "albums");
    request.recording_shelves = true;
    let rows = repo.discover(&me, &request).await.unwrap();
    assert_eq!(rows.len(), 3);
    for (key, target) in
        [("albums", album), ("songs", single), ("videos", video)]
    {
        let row = rows.iter().find(|r| r.section == key).unwrap();
        assert_eq!(row.entry.target, target);
        assert_eq!(row.card.as_ref().unwrap().video, key == "videos");
    }
    request.query = Some("Outside".into());
    assert!(!request.valid());
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn album_resume_is_per_listener_and_crosses_disc_boundaries(
    pool: PgPool,
) {
    let lib = library(&pool, LibraryFamily::Music).await;
    let listener = account(&pool, "listening").await;
    let other = account(&pool, "other").await;
    let album = item(&pool, lib, ItemKind::Release, "Tides").await;
    let first = item(&pool, lib, ItemKind::Recording, "One").await;
    let second = item(&pool, lib, ItemKind::Recording, "Two").await;
    let last = item(&pool, lib, ItemKind::Recording, "Three").await;
    for (position, target) in [first, second, last].into_iter().enumerate() {
        let notes = json!({"music":{"track":position%2+1,"disc":1+position/2,"duration_ms":40000}});
        published(&pool, target, Content::Audio, notes).await;
        connect(&pool, album, target, "album", position as i32).await;
    }
    let repo = PostgresCatalogRepository::new(pool.clone());
    let overview = repo
        .detail(&listener, album)
        .await
        .unwrap()
        .overview
        .unwrap();
    assert_eq!((overview.tracks, overview.discs), (3, 2));
    assert!(overview.listening.is_none());
    sqlx::query("INSERT INTO catalog_viewers(account_id,library_id,item_id,finished,last_play,position_ms)
        VALUES ($1,$2,$3,true,now()-interval '1 day',NULL),($1,$2,$4,false,now(),15800)")
        .bind(listener.account_id()).bind(lib.0).bind(first.item.0).bind(second.item.0).execute(&pool).await.unwrap();
    let detail = repo.detail(&listener, album).await.unwrap();
    let overview = detail.overview.unwrap();
    assert!(overview.valid_for(&detail.summary, &detail.orderings));
    let resume = overview.listening.unwrap();
    assert_eq!(
        (resume.item, resume.position, resume.position_ms),
        (second.item, 1, Some(15800))
    );
    assert_eq!(resume.title.as_deref(), Some("Two"));
    let song = repo.detail(&listener, second).await.unwrap();
    let mut facts = song.overview.unwrap();
    assert!(facts.valid_for(&song.summary, &song.orderings));
    let place = facts.siblings.unwrap();
    assert_eq!(
        (place.parent, place.position, place.revision),
        (album.item, 1, resume.revision)
    );
    facts.siblings.as_mut().unwrap().parent = last.item;
    assert!(!facts.valid_for(&song.summary, &song.orderings));
    facts.siblings.as_mut().unwrap().parent = album.item;
    facts.siblings.as_mut().unwrap().position = u32::MAX;
    assert!(!facts.valid_for(&song.summary, &song.orderings));
    assert!(
        repo.detail(&other, album)
            .await
            .unwrap()
            .overview
            .unwrap()
            .listening
            .is_none()
    );
    let page = repo
        .children(
            &listener,
            &ChildrenRequest {
                parent: album,
                scheme: "album".into(),
                limit: 2,
                cursor: Some(OrderCursor {
                    parent: album,
                    scheme: "album".into(),
                    revision: resume.revision,
                    after: resume.position - 1,
                }),
            },
        )
        .await
        .unwrap();
    assert_eq!(page.entries[0].child, second);
    assert_eq!(page.entries[1].child, last);
    sqlx::query("UPDATE catalog_viewers SET finished=true,position_ms=0,plays=1 WHERE item_id=$1")
        .bind(second.item.0).execute(&pool).await.unwrap();
    let next = repo
        .detail(&listener, album)
        .await
        .unwrap()
        .overview
        .unwrap()
        .listening
        .unwrap();
    assert_eq!(
        (next.item, next.position, next.position_ms),
        (last.item, 2, None)
    );
    sqlx::query("INSERT INTO catalog_viewers(account_id,library_id,item_id,finished,last_play,position_ms)
        VALUES($1,$2,$3,true,now(),0)")
        .bind(listener.account_id()).bind(lib.0).bind(last.item.0).execute(&pool).await.unwrap();
    assert!(
        repo.detail(&listener, album)
            .await
            .unwrap()
            .overview
            .unwrap()
            .listening
            .is_none()
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn neighboring_songs_require_a_distinct_edition_and_occurrence(
    pool: PgPool,
) {
    let lib = library(&pool, LibraryFamily::Music).await;
    let user = account(&pool, "reader").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let single = item(&pool, lib, ItemKind::Release, "Daylight").await;
    let bonus = item(&pool, lib, ItemKind::Release, "Daylight").await;
    let song = item(&pool, lib, ItemKind::Recording, "Daylight").await;
    let other = item(&pool, lib, ItemKind::Recording, "Illumination").await;
    for recording in [song, other] {
        published(
            &pool,
            recording,
            Content::Audio,
            json!({"music":{"duration_ms":40000}}),
        )
        .await;
    }
    connect(&pool, single, song, "album", 0).await;
    assert!(
        repo.detail(&user, song)
            .await
            .unwrap()
            .overview
            .unwrap()
            .siblings
            .is_none()
    );
    connect(&pool, single, other, "album", 1).await;
    assert_eq!(
        repo.detail(&user, song)
            .await
            .unwrap()
            .overview
            .unwrap()
            .siblings
            .unwrap()
            .parent,
        single.item
    );
    connect(&pool, bonus, song, "album", 2).await;
    let shared = repo.detail(&user, song).await.unwrap().overview.unwrap();
    assert!(shared.siblings.is_none());
    assert_eq!(shared.parents.len(), 2);
    sqlx::query("INSERT INTO catalog_placements(library_id,parent_id,child_id,scheme,position)
        VALUES($1,$2,$3,'album',2)").bind(lib.0).bind(single.item.0).bind(other.item.0).execute(&pool).await.unwrap();
    assert!(
        repo.detail(&user, other)
            .await
            .unwrap()
            .overview
            .unwrap()
            .siblings
            .is_none()
    );
}
