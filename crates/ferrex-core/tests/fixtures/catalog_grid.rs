//! Synthetic libraries on the migrated database. No scanner or media files.
use super::*;
use serde_json::{Value, json};

fn grid(library: LibraryId, view: &str) -> GridRequest {
    GridRequest {
        library,
        query: CatalogGridQuery {
            view: view.into(),
            sort: "title".into(),
            limit: PAGE_LIMIT,
            ..Default::default()
        },
    }
}

async fn tags(pool: &PgPool, item: ItemRef, value: Value, search: &str) {
    sqlx::query(
        "INSERT INTO catalog_media_notes(library_id,item_id,notes,search_text)
         VALUES($1,$2,$3,$4)",
    )
    .bind(item.library.0)
    .bind(item.item.0)
    .bind(value)
    .bind(search)
    .execute(pool)
    .await
    .unwrap();
}

async fn place(pool: &PgPool, parent: ItemRef, child: ItemRef, n: i32) {
    sqlx::query(
        "INSERT INTO catalog_placements(library_id,parent_id,child_id,scheme,position)
         SELECT library_id,id,$3,CASE WHEN kind='music.release' THEN 'album' ELSE 'story' END,$4
           FROM catalog_items WHERE library_id=$1 AND id=$2",
    )
    .bind(parent.library.0)
    .bind(parent.item.0)
    .bind(child.item.0)
    .bind(n)
    .execute(pool)
    .await
    .unwrap();
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn music_windows_pin_both_clocks_and_count_only_eligible_rows(
    pool: PgPool,
) {
    let lib = library(&pool, LibraryFamily::Music).await;
    let other = library(&pool, LibraryFamily::Music).await;
    let me = account(&pool, "music-windows").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    item(&pool, other, ItemKind::Recording, "Foreign").await;
    sqlx::query(
        "INSERT INTO catalog_items(library_id,family,kind,title)
        SELECT $1,'music','music.recording','Title '||lpad((n / 3)::text,3,'0')
          FROM generate_series(0,122) n",
    )
    .bind(lib.0)
    .execute(&pool)
    .await
    .unwrap();
    let video = item(&pool, lib, ItemKind::Recording, "Clip").await;
    tags(&pool, video, json!({"music":{"video":true}}), "").await;
    let disc = item(&pool, lib, ItemKind::Recording, "Whole disc").await;
    let cue = item(&pool, lib, ItemKind::Recording, "Excerpt").await;
    sqlx::query("INSERT INTO catalog_cue_tracks(library_id,source_id,item_id,first_frame,after_frame,sample_rate,duration_ms)
                 VALUES($1,$2,$3,0,-1,44100,14000)")
        .bind(lib.0).bind(disc.item.0).bind(cue.item.0).execute(&pool).await.unwrap();
    let mut request = grid(lib, "songs");
    let first = repo.grid(&me, &request).await.unwrap();
    assert_eq!(first.grid.total, 124);
    assert_eq!(first.grid.groups, [("E".into(), 1), ("T".into(), 123)]);
    let mut reverse = request.clone();
    reverse.query.descending = true;
    assert_eq!(
        repo.grid(&me, &reverse).await.unwrap().grid.groups,
        [("T".into(), 123), ("E".into(), 1)]
    );
    assert_eq!(first.grid.cards[0].duration_ms, Some(14000));
    assert_eq!(first.entries[0].target, cue);
    request.query.revision = Some(first.revision);
    request.query.viewer_revision = first.grid.viewer_revision;
    let mut ids = std::collections::HashSet::new();
    for (offset, n) in [(100, 24), (0, 50), (50, 50), (u32::MAX, 0)] {
        request.query.offset = offset;
        let page = repo.grid(&me, &request).await.unwrap();
        assert_eq!(page.grid.offset, offset);
        assert!(page.grid.groups.is_empty());
        assert_eq!(page.grid.total, 124);
        assert_eq!(page.entries.len(), n);
        assert_eq!(page.grid.cards.len(), n);
        for entry in page.entries {
            assert_eq!(entry.target.library, lib);
            assert!(ids.insert(entry.target.item));
        }
    }
    assert!(!ids.contains(&disc.item) && !ids.contains(&video.item));
    request.query.offset = 0;
    request.query.descending = true;
    request.query.limit = 0;
    assert!(repo.grid(&me, &request).await.is_err());
    request.query.limit = 51;
    assert!(repo.grid(&me, &request).await.is_err());
    request.query.limit = 1;
    assert_eq!(
        repo.grid(&me, &request).await.unwrap().entries[0].title,
        "Title 040"
    );
    sqlx::query(
        "INSERT INTO catalog_viewers(account_id,library_id,item_id,favorite)
                 VALUES($1,$2,$3,true)",
    )
    .bind(me.account_id())
    .bind(lib.0)
    .bind(cue.item.0)
    .execute(&pool)
    .await
    .unwrap();
    assert!(matches!(
        repo.grid(&me, &request).await,
        Err(MediaError::Conflict(_))
    ));
    let latest = repo.grid(&me, &grid(lib, "songs")).await.unwrap();
    let idle = ChangesRequest {
        library: lib,
        after: first.revision,
        limit: 10,
    };
    let pulse = repo.changes(&me, &idle).await.unwrap();
    assert!(pulse.entries.is_empty());
    assert_eq!(pulse.head, first.revision);
    assert_ne!(pulse.viewer_revision, first.grid.viewer_revision);
    assert_eq!(pulse.viewer_revision, latest.grid.viewer_revision);
    let other_account = account(&pool, "second-viewer").await;
    let visitor = repo.changes(&other_account, &idle).await.unwrap();
    assert_eq!(visitor.viewer_revision, first.grid.viewer_revision);
    request.query.viewer_revision = None;
    let jump = repo.grid(&me, &request).await.unwrap();
    assert_eq!(jump.grid.viewer_revision, latest.grid.viewer_revision);
    request.query.sort = "plays".into();
    assert!(repo.grid(&me, &request).await.is_err());
    request.query.viewer_revision = latest.grid.viewer_revision;
    let popular = repo.grid(&me, &request).await.unwrap();
    assert_eq!(popular.entries.len(), 1);
    assert!(latest.grid.cards[0].favorite);
    item(&pool, lib, ItemKind::Recording, "New").await;
    assert!(matches!(
        repo.grid(&me, &request).await,
        Err(MediaError::Conflict(_))
    ));
    let disabled = repo.with_features(Default::default());
    assert!(matches!(
        disabled.grid(&me, &grid(lib, "songs")).await,
        Err(MediaError::NotFound(_))
    ));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn recordings_combine_category_search_topics_and_account_facts(
    pool: PgPool,
) {
    let lib = library(&pool, LibraryFamily::Music).await;
    let me = account(&pool, "records").await;
    let other = account(&pool, "guest").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let album = item(&pool, lib, ItemKind::Release, "Harbor").await;
    tags(
        &pool,
        album,
        json!({"music":{"album_artists":["Trio"],"year":2021}}),
        "Trio",
    )
    .await;
    let mut tracks = Vec::new();
    for (n, (disc, track, genre)) in [
        (2, 1, "Jazz"),
        (1, 10, "Jazz"),
        (1, 2, "Jazz"),
        (1, 1, "Jazz rock"),
    ]
    .into_iter()
    .enumerate()
    {
        let song = item(&pool, lib, ItemKind::Recording, "Repeat").await;
        tags(
            &pool,
            song,
            json!({"music":{
            "album":"Harbor","artists":["Trio"],"year":2021,
            "disc":disc,"track":track,"genres":[genre],"codec":"FLAC",
            "duration_ms":90000,"sample_rate":44100,"bits_per_sample":16
        },"lyrics":{"text":"private lyric payload"}}),
            "Trio 100%_",
        )
        .await;
        place(&pool, album, song, n as i32).await;
        tracks.push(song);
    }
    let mut request = grid(lib, "songs");
    let q = &mut request.query;
    q.query = "100%_".into();
    q.filters = vec![
        ("genres".into(), "jazz".into()),
        ("years".into(), "2021".into()),
    ];
    q.sort = "album".into();
    q.descending = true;
    let page = repo.grid(&me, &request).await.unwrap();
    assert_eq!(page.grid.total, 3);
    assert_eq!(
        page.entries.iter().map(|e| e.target).collect::<Vec<_>>(),
        [tracks[2], tracks[1], tracks[0]]
    );
    assert_eq!(page.grid.groups, [("H".into(), 3)]);
    let mut refined = request.clone();
    refined
        .query
        .filters
        .push(("artwork".into(), "missing".into()));
    for (key, letter) in [
        ("title", "R"),
        ("artist", "T"),
        ("year", "2021"),
        ("duration", "1 min"),
        ("rating", "Unrated"),
        ("last_play", "Never"),
    ] {
        refined.query.sort = key.into();
        let info = repo.grid(&me, &refined).await.unwrap().grid;
        assert_eq!(info.groups, [(letter.to_owned(), 3)], "{key}");
    }
    refined.query.filters.last_mut().unwrap().1 = "present".into();
    let blank = repo.grid(&me, &refined).await.unwrap().grid;
    assert!(blank.groups.is_empty() && blank.total == 0);
    let first = &page.grid.cards[0];
    assert_eq!((first.disc, first.track), (Some(1), Some(2)));
    assert_eq!(first.duration_ms, Some(90000));
    assert_eq!(first.quality.as_deref(), Some("FLAC · 16-bit · 44.1 kHz"));
    let output = serde_json::to_string(&page).unwrap();
    assert!(!output.contains("lyric") && !output.contains("path"));
    let mut albums = grid(lib, "albums");
    albums.query.filters = request.query.filters.clone();
    albums.query.activity = Some("unplayed".into());
    let group = repo.grid(&me, &albums).await.unwrap();
    assert_eq!(group.grid.total, 1);
    assert_eq!(group.grid.cards[0].artist.as_deref(), Some("Trio"));
    assert_eq!(group.grid.cards[0].year, Some(2021));
    assert_eq!(
        repo.discover(&me, &discovery(&me, lib)).await.unwrap()[0]
            .entry
            .byline
            .as_deref(),
        Some("Trio · 2021")
    );
    sqlx::query("INSERT INTO catalog_viewers(account_id,library_id,item_id,favorite,rating,plays,position_ms,last_play)
                 VALUES($1,$2,$3,true,4,2,1234,now())")
        .bind(me.account_id()).bind(lib.0).bind(tracks[1].item.0)
        .execute(&pool).await.unwrap();
    assert_eq!(repo.grid(&me, &albums).await.unwrap().grid.total, 0);
    albums.query.activity = Some("resume".into());
    assert_eq!(repo.grid(&me, &albums).await.unwrap().grid.total, 1);
    for activity in ["favorites", "rated", "resume", "recent", "top"] {
        request.query.activity = Some(activity.into());
        let page = repo.grid(&me, &request).await.unwrap();
        assert_eq!(page.grid.total, 1, "{activity}");
        assert_eq!(page.entries[0].target, tracks[1]);
        let card = &page.grid.cards[0];
        assert!(card.favorite);
        assert_eq!(
            (card.plays, card.rating, card.position_ms),
            (2, 4, Some(1234))
        );
        assert_eq!(repo.grid(&other, &request).await.unwrap().grid.total, 0);
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn anime_masks_spoilers_and_follows_shared_completion(pool: PgPool) {
    let lib = library(&pool, LibraryFamily::MixedVideo).await;
    let me = account(&pool, "viewer").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let show = item(&pool, lib, ItemKind::Series, "Harbor").await;
    tags(
        &pool,
        show,
        json!({"anime":{"studios":["Studio"],"genres":["Drama"],"year":2024}}),
        "Harbor",
    )
    .await;
    let ep = item(&pool, lib, ItemKind::Episode, "The ending").await;
    sqlx::query("INSERT INTO catalog_artwork(library_id,item_id,slot,revision,provenance,fingerprint,jpeg,width,height)
        VALUES($1,$2,'thumbnail',1,'sidecar','last-frame',$3,640,360)")
        .bind(lib.0).bind(ep.item.0).bind(vec![1u8]).execute(&pool).await.unwrap();
    // Like a real import, the episode needs a playable rendition before
    // either the grid or the story order can advertise its still.
    let version = edition(&pool, ep).await;
    rendition(
        &pool,
        ep,
        version,
        Content::AudioVideo,
        &[PartId::generate()],
    )
    .await;
    let next = item(&pool, lib, ItemKind::Episode, "Next").await;
    place(&pool, show, ep, 0).await;
    place(&pool, show, next, 1).await;
    tags(
        &pool,
        ep,
        json!({"anime":{
            "series":"Harbor","episode":"The ending","absolute":"13",
            "season":2,"synopsis":"The ending explained","year":2024
        }}),
        "Harbor finale",
    )
    .await;
    sqlx::query("INSERT INTO catalog_viewers(account_id,library_id,item_id,hide_episode_titles)
                 VALUES($1,$2,$3,true)")
        .bind(me.account_id()).bind(lib.0).bind(show.item.0).execute(&pool).await.unwrap();
    let mut request = grid(lib, "episodes");
    request.query.query = "finale".into();
    request.query.filters = vec![
        ("studios".into(), "Studio".into()),
        ("genres".into(), "Drama".into()),
    ];
    let page = repo.grid(&me, &request).await.unwrap();
    assert_eq!(page.grid.total, 1);
    assert!(
        page.grid.groups.is_empty(),
        "a protected episode must not reveal its initial"
    );
    let mut present = grid(lib, "series");
    present
        .query
        .filters
        .push(("artwork".into(), "missing".into()));
    let shows_without_art = repo.grid(&me, &present).await.unwrap();
    assert_eq!(shows_without_art.grid.total, 1);
    assert!(shows_without_art.grid.valid_groups());
    let card = &page.grid.cards[0];
    assert!(page.entries[0].available);
    assert!(card.still.is_none());
    let story = ChildrenRequest {
        parent: show,
        scheme: "story".into(),
        limit: 8,
        cursor: None,
    };
    let order = repo.children(&me, &story).await.unwrap();
    assert_eq!(order.titles[0].target, ep);
    assert!(order.cards[0].still.is_none());
    let old_request = ArtworkRequest {
        target: ep,
        slot: ArtSlot::Thumbnail,
        revision: 1,
    };
    assert!(repo.artwork(&me, &old_request).await.is_err());
    let other = account(&pool, "unmasked").await;
    assert_eq!(repo.artwork(&other, &old_request).await.unwrap(), [1]);
    let mut search = discovery(&me, lib);
    search.query = Some("finale".into());
    let masked = repo.discover(&me, &search).await.unwrap();
    assert_eq!(masked[0].entry.target, ep);
    assert_ne!(masked[0].entry.title, "The ending");
    assert!(masked[0].card.as_ref().unwrap().still.is_none());
    sqlx::query("INSERT INTO catalog_viewers(account_id,library_id,item_id,position_ms,last_play)
                 VALUES($1,$2,$3,12000,now())")
        .bind(other.account_id()).bind(lib.0).bind(ep.item.0).execute(&pool).await.unwrap();
    let home = repo
        .discover(&other, &discovery(&other, lib))
        .await
        .unwrap();
    let watching = home.iter().find(|e| e.section == "watching").unwrap();
    assert_eq!(watching.entry.target, ep);
    let reading = watching.card.as_ref().unwrap();
    assert_eq!(reading.position_ms, Some(12_000));
    assert_eq!(reading.still.as_ref().unwrap().width, 640);
    assert!(
        repo.discover(&me, &discovery(&me, lib))
            .await
            .unwrap()
            .iter()
            .all(|e| e.section != "watching")
    );
    assert_eq!(card.series.as_deref(), Some("Harbor"));
    assert_eq!(card.season, Some(2));
    assert_eq!(card.episode.as_deref(), Some("13"));
    assert_eq!(page.entries[0].title, "Harbor · S02 E13");
    assert!(!serde_json::to_string(&page).unwrap().contains("The ending"));
    request.query.revision = Some(page.revision);
    request.query.viewer_revision = page.grid.viewer_revision;
    let mut shows = grid(lib, "series");
    shows.query.activity = Some("unplayed".into());
    assert_eq!(repo.grid(&me, &shows).await.unwrap().grid.total, 1);
    sqlx::query("INSERT INTO reviewed_watch_links(library_id,subject_id,item_id,source_key,target_key,episode_id,label,destination)
        VALUES($1,$2,$3,'mixed:' || $3::uuid::text,'v1:tmdb:episode:12:2:1',123,'Episode','Ordinary')")
        .bind(lib.0).bind(show.item.0).bind(ep.item.0).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO user_global_watch_state(owner_id,canonical_media_key,is_watched,completion_count)
        VALUES($1,'v1:tmdb:episode:12:2:1',true,3)")
        .bind(me.account_id()).execute(&pool).await.unwrap();
    assert!(matches!(
        repo.grid(&me, &request).await,
        Err(MediaError::Conflict(_))
    ));
    request.query.revision = None;
    request.query.viewer_revision = None;
    let watched = repo.grid(&me, &request).await.unwrap();
    let poll = repo
        .changes(
            &me,
            &ChangesRequest {
                library: lib,
                after: watched.revision,
                limit: 10,
            },
        )
        .await
        .unwrap();
    assert_eq!(poll.viewer_revision, watched.grid.viewer_revision);
    assert_ne!(poll.viewer_revision, page.grid.viewer_revision);
    assert!(watched.grid.cards[0].finished);
    assert_eq!(watched.grid.cards[0].plays, 3);
    assert_eq!(watched.grid.cards[0].position_ms, None);
    assert_eq!(watched.entries[0].title, "The ending");
    let frame = watched.grid.cards[0].still.as_ref().unwrap();
    let order = repo.children(&me, &story).await.unwrap();
    assert_eq!(order.cards[0].still.as_ref(), Some(frame));
    assert_eq!(repo.artwork(&me, &old_request).await.unwrap(), [1]);
    assert_eq!(
        (frame.slot, frame.width, frame.height),
        (ArtSlot::Thumbnail, 640, 360)
    );
    assert_eq!(
        watched.grid.cards[0].synopsis.as_deref(),
        Some("The ending explained")
    );
    request.query.activity = Some("unplayed".into());
    assert_eq!(repo.grid(&me, &request).await.unwrap().grid.total, 0);
    assert_eq!(repo.grid(&me, &shows).await.unwrap().grid.total, 0);
    shows.query.activity = Some("resume".into());
    assert_eq!(repo.grid(&me, &shows).await.unwrap().grid.total, 1);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "large local library. Run when changing the indexed grid order"]
async fn large_letter_picker_and_deep_song_window(pool: PgPool) {
    let library = library(&pool, LibraryFamily::Music).await;
    let viewer = account(&pool, "large").await;
    sqlx::query("INSERT INTO catalog_items(library_id, family,kind,title)
          SELECT $1,'music','music.recording',chr(97+n/4000)||' '||lpad(n::text,6,'0')
            FROM generate_series(0,99999) AS n")
        .bind(library.0).execute(&pool).await.unwrap();
    for q in ["ANALYZE catalog_items", "ANALYZE catalog_changes"] {
        sqlx::query(q).execute(&pool).await.unwrap();
    }
    let repo = PostgresCatalogRepository::new(pool.clone());
    let mut request = grid(library, "songs");
    let begin = std::time::Instant::now();
    let head = repo.grid(&viewer, &request).await.unwrap();
    let first = begin.elapsed();
    assert_eq!(head.grid.total, 100_000);
    assert_eq!(head.grid.groups.len(), 25);
    assert_eq!(head.grid.groups[24], ("Y".to_owned(), 4000));
    request.query.revision = Some(head.revision);
    request.query.viewer_revision = head.grid.viewer_revision;
    request.query.offset = 99_950;
    let start = std::time::Instant::now();
    let tail = repo.grid(&viewer, &request).await.unwrap();
    eprintln!(
        "100,000 songs, first 50 with letter counts {first:?}, pinned final 50 {:?}",
        start.elapsed()
    );
    assert!(tail.grid.groups.is_empty());
    assert_eq!(tail.entries.first().unwrap().title, "y 099950");
    assert_eq!(tail.entries.last().unwrap().title, "y 099999");

    // None of these catalog entries has a rendition yet. Home must still
    // complete a read and must never advertise any of them for playback.
    let mut home = discovery(&viewer, library);
    home.recording_shelves = true;
    let begin = std::time::Instant::now();
    assert!(repo.discover(&viewer, &home).await.unwrap().is_empty());
    let empty = begin.elapsed();
    for n in 0..10 {
        let target = item(
            &pool,
            library,
            ItemKind::Recording,
            &format!("Published {n}"),
        )
        .await;
        let version = edition(&pool, target).await;
        rendition(
            &pool,
            target,
            version,
            Content::Audio,
            &[PartId::generate()],
        )
        .await;
    }
    let begin = std::time::Instant::now();
    let songs = repo.discover(&viewer, &home).await.unwrap();
    eprintln!(
        "100,000 unavailable songs on Home {empty:?}, with 10 new playable files {:?}",
        begin.elapsed()
    );
    assert_eq!(songs.len(), 10);
    assert!(songs.iter().all(
        |r| r.section == "songs" && r.entry.title.starts_with("Published ")
    ));
}
