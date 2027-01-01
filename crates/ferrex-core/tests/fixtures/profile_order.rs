//! Profile changes must leave the regular stream and watch ledger alone.
use super::*;
use ferrex_core::database::{
    repositories::watch_status::PostgresWatchStatusRepository,
    repository_ports::watch_status::WatchStatusRepository,
};

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_profile_order_follows_viewer_without_moving_episode_history(
    pool: PgPool,
) {
    let series = library(&pool, LibraryFamily::Series).await;
    let films = library(&pool, LibraryFamily::Movies).await;
    let show = ItemRef {
        library: series,
        item: ItemId::generate(),
    };
    let season = Uuid::new_v4();
    let enabled = sqlx::postgres::PgPoolOptions::new()
        .max_connections(5)
        .after_connect(|conn, _| {
            Box::pin(async move {
                sqlx::query("SET ferrex.catalog_anime='on'")
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .unwrap();
    sqlx::query("UPDATE libraries SET anime_profile=true WHERE id=$1")
        .bind(series.0)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,7,'Harbor')")
        .bind(show.item.0).bind(series.0).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO season_references(id,series_id,library_id,season_number,tmdb_series_id)
                VALUES($1,$2,$3,1,7)")
        .bind(season).bind(show.item.0).bind(series.0).execute(&pool).await.unwrap();
    let mut episodes = Vec::new();
    for number in 1..=3_i16 {
        let ep = ItemRef {
            library: series,
            item: ItemId::generate(),
        };
        let file = Uuid::new_v4();
        episodes.push((ep, file));
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
                    VALUES($1,$2,$3,'episode',$4,$5,50)")
            .bind(file).bind(series.0).bind(ep.item.0).bind(format!("/legacy/E{number}.mkv"))
            .bind(format!("E{number}.mkv")).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id)
                    VALUES($1,$2,$3,$4,1,$5,7)")
            .bind(ep.item.0).bind(show.item.0).bind(season).bind(file).bind(number).execute(&pool).await.unwrap();
        let tags = AnimeTags {
            aliases: vec!["港".into(), "Minato".into()],
            absolute: Some((number + 12).to_string()),
            chronological: Some((4 - number) as u32),
            ..Default::default()
        };
        sqlx::query("INSERT INTO episode_file_memberships(file_id,episode_id,position,source) VALUES($1,$2,0,$3)")
            .bind(file).bind(ep.item.0).bind(serde_json::json!({"sidecar":{"anime":tags}})).execute(&pool).await.unwrap();
    }
    let first = account(&pool, "profile-a").await;
    let second = account(&pool, "profile-b").await;
    for viewer in [&first, &second] {
        sqlx::query("INSERT INTO user_episode_state(user_id,tmdb_series_id,season_number,episode_number,position,duration,last_watched,is_completed)
                      VALUES($1,7,1,1,1200,1200,(extract(epoch FROM now())*1000)::bigint,true)")
            .bind(viewer.account_id()).execute(&pool).await.unwrap();
    }
    let repo = PostgresCatalogRepository::new(enabled.clone());
    let detail = repo.detail(&first, show).await.unwrap();
    let find = PageRequest {
        library: series,
        limit: 10,
        cursor: None,
        filter: Some(CatalogFilter {
            view: "series".into(),
            query: "minato".into(),
        }),
    };
    let matches = repo.page(&first, &find).await.unwrap().entries;
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].target, show);
    let aliases = &detail
        .media
        .as_ref()
        .unwrap()
        .anime
        .as_ref()
        .unwrap()
        .aliases;
    assert_eq!(aliases.len(), 2);
    assert!(aliases.iter().any(|a| a == "港"));
    use ferrex_core::api::types::search::GlobalSearchRequest;
    use ferrex_core::database::{
        repositories::query::PostgresQueryRepository,
        repository_ports::query::QueryRepository,
    };
    let query = GlobalSearchRequest::new("Minato");
    let global = PostgresQueryRepository::new(enabled.clone());
    assert_eq!(
        global
            .global_search_media_ids(&query, &first, 0, 10)
            .await
            .unwrap(),
        [ferrex_model::MediaID::Series(ferrex_model::SeriesID(
            show.item.0
        ))]
    );
    let off_global = PostgresQueryRepository::new(pool.clone());
    assert!(
        off_global
            .global_search_media_ids(&query, &first, 0, 10)
            .await
            .unwrap()
            .is_empty()
    );
    let query = GlobalSearchRequest::new("Minato S01E02");
    assert_eq!(
        global
            .global_search_media_ids(&query, &first, 0, 10)
            .await
            .unwrap(),
        [ferrex_model::MediaID::Episode(ferrex_model::EpisodeID(
            episodes[1].0.item.0
        ))]
    );
    for scheme in ["season", "story", "chronological", "absolute", "broadcast"]
    {
        assert!(detail.orderings.iter().any(|s| s == scheme), "{scheme}");
    }
    assert!(!detail.orderings.iter().any(|s| s == "disc"));
    let selected = ViewerEdit {
        target: show,
        revision: 0,
        favorite: false,
        rating: 0,
        lyric_offset_ms: 0,
        dialogue: None,
        watch_order: Some("chronological".into()),
        hide_episode_titles: None,
    };
    for _ in 0..2 {
        let saved = repo
            .edit_viewer(&first, &selected)
            .await
            .unwrap()
            .media
            .unwrap()
            .viewer
            .unwrap();
        assert_eq!(saved.revision, 1);
        assert_eq!(saved.watch_order.as_deref(), Some("chronological"));
    }
    for attempt in [
        ViewerEdit {
            watch_order: Some("absolute".into()),
            ..selected.clone()
        },
        ViewerEdit {
            revision: 1,
            watch_order: Some("disc".into()),
            ..selected.clone()
        },
        ViewerEdit {
            revision: 1,
            favorite: true,
            ..selected.clone()
        },
    ] {
        assert!(repo.edit_viewer(&first, &attempt).await.is_err());
    }
    let order = ChildrenRequest {
        parent: show,
        scheme: "chronological".into(),
        cursor: None,
        limit: 2,
    };
    let children = repo.children(&first, &order).await.unwrap();
    assert_eq!(children.entries[0].child, episodes[2].0);
    assert_eq!(children.entries[1].child, episodes[1].0);
    let last = repo
        .children(
            &first,
            &ChildrenRequest {
                cursor: children.next,
                ..order.clone()
            },
        )
        .await
        .unwrap();
    assert_eq!(last.entries[0].child, episodes[0].0);
    // A client opening this season from a mixed collection need not have
    // visited the show, loaded a series bundle or requested a stream.
    let select = |origin| OrderAction::Episodes {
        library: series,
        origin,
        offset: 0,
    };
    let start = collection_video_id("season", season).unwrap();
    let OrderReply::Episodes(reverse) =
        repo.working_order(&first, select(start)).await.unwrap()
    else {
        panic!("season order")
    };
    assert!(reverse.valid());
    assert_eq!(
        reverse
            .episodes
            .iter()
            .map(|e| (e.id, e.file))
            .collect::<Vec<_>>(),
        episodes
            .iter()
            .rev()
            .map(|(ep, file)| (ep.item.0, *file))
            .collect::<Vec<_>>()
    );
    let OrderReply::Episodes(aired) =
        repo.working_order(&second, select(start)).await.unwrap()
    else {
        panic!("regular order")
    };
    assert_eq!(aired.episodes[0].id, episodes[0].0.item.0);
    assert_ne!(aired.observation, reverse.observation);
    let from = collection_video_id("episode", episodes[1].0.item.0).unwrap();
    let OrderReply::Episodes(tail) =
        repo.working_order(&first, select(from)).await.unwrap()
    else {
        panic!("anchored order")
    };
    assert_eq!(tail.total, 2);
    assert_eq!(tail.episodes[1].id, episodes[0].0.item.0);
    assert!(
        repo.working_order(
            &first,
            OrderAction::Episodes {
                library: films,
                origin: start,
                offset: 0
            }
        )
        .await
        .is_err()
    );
    assert!(
        repo.working_order(
            &first,
            OrderAction::Episodes {
                library: series,
                origin: start,
                offset: 1
            }
        )
        .await
        .is_err()
    );
    // A reviewed schedule expands a series in the owner's viewing order,
    // even before the desktop has opened any of the episode details.
    {
        use ferrex_core::api::types::{
            channels::programme::{
                ProgrammeAction, ProgrammeReply, ProgrammeSelection,
            },
            collections::{
                CollectionId, CollectionTarget, EditOrderedCollection,
                OrderedCollectionEdit,
            },
        };
        use ferrex_core::database::repositories::{
            catalog::CatalogFeatures, channels::PostgresChannelRepository,
            collections::PostgresCollectionRepository,
        };
        let id = CollectionId::new();
        let owner = first.account_id();
        sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id) VALUES($1,$2,'Harbor night','user',$3)")
            .bind(id.0).bind(id.stable_key()).bind(owner).execute(&pool).await.unwrap();
        let features = CatalogFeatures {
            anime: true,
            ..Default::default()
        };
        let lists = PostgresCollectionRepository::new(enabled.clone());
        let base = lists.ordered_page(owner, id, 0, features).await.unwrap();
        let target = CollectionTarget::Video {
            library: series,
            media_id: collection_video_id("series", show.item.0).unwrap(),
        };
        let saved = lists
            .edit_ordered(
                owner,
                id,
                EditOrderedCollection {
                    operation_id: Uuid::now_v7(),
                    expected_revision: base.revision,
                    observation: base.observation,
                    edits: vec![OrderedCollectionEdit::Save { target }],
                    keep_all: false,
                },
                features,
            )
            .await
            .unwrap();
        let channels = PostgresChannelRepository::new(enabled.clone());
        let request = ProgrammeAction::Preview(ProgrammeSelection {
            title: "Weekly".into(),
            collection: id,
            revision: saved.revision,
            offset: 0,
            limit: 50,
            independent: false,
        });
        let ProgrammeReply::Preview(preview) =
            channels.programme(&first, features, request).await.unwrap()
        else {
            panic!("missing schedule")
        };
        assert_eq!(preview.cards.len(), preview.entries.len());
        assert!(preview.cards.iter().zip(&preview.entries).all(
            |(card, entry)| {
                card.id == entry.occurrence_id
                    && card.title == entry.title
                    && card.music.is_none()
                    && card.target.is_some_and(|t| {
                        t.library() == entry.media_id.reference.library
                    })
            }
        ));
        assert_eq!(
            preview
                .entries
                .iter()
                .map(|e| e.media_id.reference)
                .collect::<Vec<_>>(),
            episodes
                .iter()
                .rev()
                .map(|(item, _)| *item)
                .collect::<Vec<_>>()
        );
    }
    let ep = repo.detail(&first, episodes[2].0).await.unwrap();
    assert_eq!(
        ep.media.unwrap().anime.unwrap().absolute.as_deref(),
        Some("15")
    );
    let original = repo
        .open(&first, &open(episodes[2].0, Presentation::Video))
        .await
        .unwrap();
    assert_eq!(original.delivery, Delivery::FilmTicket);
    assert_eq!(original.manifest.parts[0].asset.0, episodes[2].1);
    for (db, viewer, next) in [
        (&enabled, &first, 2),
        (&enabled, &second, 1),
        (&pool, &first, 1),
    ] {
        let watch = PostgresWatchStatusRepository::new(db.clone());
        let status = watch
            .get_series_watch_status_authorized(viewer, 7)
            .await
            .unwrap();
        assert_eq!((status.total_episodes, status.watched), (3, 1));
        assert_eq!(
            status.next_episode.unwrap().playable_media_id,
            Some(episodes[next].0.item.0)
        );
        let home = watch
            .get_continue_watching_authorized(viewer, 5)
            .await
            .unwrap();
        assert_eq!(home[0].action_target.media_id, episodes[next].0.item.0);
    }
    let preference = ViewerEdit {
        revision: 1,
        dialogue: Some("ja/en".into()),
        watch_order: None,
        ..selected.clone()
    };
    for _ in 0..2 {
        let saved = repo
            .edit_viewer(&first, &preference)
            .await
            .unwrap()
            .media
            .unwrap()
            .viewer
            .unwrap();
        assert_eq!(saved.revision, 2);
        assert_eq!(saved.dialogue.as_deref(), Some("ja/en"));
        assert_eq!(saved.watch_order.as_deref(), Some("chronological"));
    }
    let again = ViewerEdit {
        revision: 2,
        ..selected.clone()
    };
    repo.edit_viewer(&first, &again).await.unwrap();
    let forward: Vec<_> =
        episodes.iter().map(|(target, _)| target.item.0).collect();
    let reverse: Vec<_> = forward.iter().copied().rev().collect();
    let file = episodes[0].1;
    sqlx::query("UPDATE episode_file_memberships SET source=jsonb_set(source,'{sidecar,anime,candidate_markers}',$2) WHERE file_id=$1")
        .bind(file)
        .bind(serde_json::json!([{"kind":"opening","start_ms":6000,"end_ms":96000}]))
        .execute(&pool).await.unwrap();
    assert!(
        repo.playback_sequence(&first, file)
            .await
            .unwrap()
            .unwrap()
            .markers
            .is_empty()
    );
    for seconds in [90, 1440] {
        sqlx::query("UPDATE media_files SET technical_metadata=$2 WHERE id=$1")
            .bind(file)
            .bind(serde_json::json!({"duration":seconds}))
            .execute(&pool)
            .await
            .unwrap();
        let verified =
            repo.playback_sequence(&first, file).await.unwrap().unwrap();
        assert_eq!(verified.markers.len(), usize::from(seconds == 1440));
    }
    assert!(
        repo.playback_sequence(&first, episodes[1].1)
            .await
            .unwrap()
            .unwrap()
            .markers
            .is_empty()
    );
    let ticket = repo
        .playback_sequence(&first, episodes[0].1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ticket.episodes, reverse);
    assert_eq!(ticket.dialogue.as_deref(), Some("ja/en"));
    assert_eq!(ticket.markers[0].kind, MarkerKind::Opening);
    assert_eq!(ticket.markers[0].end_ms, 96_000);
    assert!(ticket.stop_after.is_empty());
    let regular = repo
        .playback_sequence(&second, episodes[0].1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(regular.episodes, forward);
    assert!(regular.dialogue.is_none());
    assert!(
        PostgresCatalogRepository::new(pool.clone())
            .playback_sequence(&first, episodes[0].1)
            .await
            .unwrap()
            .is_none()
    );
    // Only a real sidecar change retires a cursor. Identical evidence,
    // including a second pass, neither republishes nor re-probes the episode.
    use ferrex_core::database::{
        repositories::library::PostgresLibraryRepository,
        repository_ports::library::LibraryRepository,
    };
    let library_repo = PostgresLibraryRepository::new(enabled.clone());
    let evidence = [(
        episodes[1].1,
        AnimeTags {
            absolute: Some("14".into()),
            chronological: Some(0),
            ..Default::default()
        },
    )];
    let mut marked = evidence.clone();
    marked[0].1.candidate_markers.push(Marker {
        kind: MarkerKind::Recap,
        start_ms: 0,
        end_ms: 18000,
    });
    sqlx::query("UPDATE media_files SET technical_metadata=$2 WHERE id=$1")
        .bind(episodes[1].1)
        .bind(serde_json::json!({"duration":1440}))
        .execute(&pool)
        .await
        .unwrap();
    library_repo
        .refresh_episode_orders(series, &marked)
        .await
        .unwrap();
    let marked_ticket = repo
        .playback_sequence(&first, episodes[1].1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(marked_ticket.markers, marked[0].1.candidate_markers);
    // A reviewed suppression applies to the old regular-episode ticket
    // too. No second prompt can jump through a newly protected scene.
    let selected_file = episodes[1].1;
    sqlx::query("INSERT INTO playback_markers(file_id,media_id,source_stamp,duration_ms,sidecar)
            SELECT id,media_id,'profile-cut',1440000,$2 FROM media_files WHERE id=$1")
        .bind(selected_file)
        .bind(serde_json::json!({"segments":[
            {"kind":"opening","start_ms":5000,"end_ms":85000},
            {"kind":"extra_scene","start_ms":1400000,"end_ms":1405000}
        ]}))
        .execute(&pool).await.unwrap();
    let fresh = repo
        .playback_sequence(&first, selected_file)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fresh.markers[0].kind, MarkerKind::Opening);
    assert_eq!(fresh.markers[1].kind, MarkerKind::PostCredits);
    // A replacement with the same duration keeps the old sidecar for
    // review. Neither it nor the earlier membership can supply a jump.
    sqlx::query(
        "UPDATE playback_markers SET source_stamp='replacement',
                sidecar_pending=true WHERE file_id=$1",
    )
    .bind(selected_file)
    .execute(&pool)
    .await
    .unwrap();
    let pending = repo
        .playback_sequence(&first, selected_file)
        .await
        .unwrap()
        .unwrap();
    assert!(pending.markers.is_empty());
    assert_eq!(pending.episodes, fresh.episodes);
    assert_eq!(pending.stop_after, fresh.stop_after);
    assert_eq!(pending.dialogue, fresh.dialogue);
    sqlx::query(
        "UPDATE playback_markers SET sidecar_pending=false,
                edited='{\"segments\":[]}',edit_stamp=source_stamp
          WHERE file_id=$1",
    )
    .bind(selected_file)
    .execute(&pool)
    .await
    .unwrap();
    let hidden = repo
        .playback_sequence(&first, selected_file)
        .await
        .unwrap()
        .unwrap();
    assert!(hidden.markers.is_empty());
    assert_eq!(hidden.episodes, marked_ticket.episodes);
    sqlx::query("DELETE FROM playback_markers WHERE file_id=$1")
        .bind(selected_file)
        .execute(&pool)
        .await
        .unwrap();
    let head = repo.children(&first, &order).await.unwrap();
    library_repo
        .refresh_episode_orders(series, &evidence)
        .await
        .unwrap();
    assert!(
        repo.children(
            &first,
            &ChildrenRequest {
                cursor: head.next,
                ..order.clone()
            }
        )
        .await
        .is_err()
    );
    let updated_ticket = repo
        .playback_sequence(&first, episodes[1].1)
        .await
        .unwrap()
        .unwrap();
    assert!(updated_ticket.markers.is_empty());
    let changed = repo.children(&first, &order).await.unwrap();
    assert_eq!(changed.entries[0].child, episodes[1].0);
    library_repo
        .refresh_episode_orders(series, &evidence)
        .await
        .unwrap();
    assert_eq!(
        repo.children(&first, &order).await.unwrap().revision,
        changed.revision
    );
    // An unplaced extra stays browsable, outside this viewer's main-story count.
    library_repo
        .refresh_episode_orders(
            series,
            &[(
                episodes[1].1,
                AnimeTags {
                    optional: true,
                    ..Default::default()
                },
            )],
        )
        .await
        .unwrap();
    let status = PostgresWatchStatusRepository::new(enabled.clone())
        .get_series_watch_status_authorized(&first, 7)
        .await
        .unwrap();
    assert_eq!((status.total_episodes, status.watched), (2, 1));
    assert_eq!(
        status.next_episode.unwrap().playable_media_id,
        Some(episodes[2].0.item.0)
    );
    let extras = repo
        .children(
            &first,
            &ChildrenRequest {
                scheme: "extras".into(),
                ..order.clone()
            },
        )
        .await
        .unwrap();
    assert_eq!(extras.entries[0].child, episodes[1].0);
    let off = PostgresCatalogRepository::new(pool.clone());
    assert!(off.page(&first, &find).await.unwrap().entries.is_empty());
    let ordinary = off.detail(&first, show).await.unwrap();
    assert_eq!(ordinary.orderings, ["season"]);
    assert!(ordinary.media.is_none());
    assert!(off.edit_viewer(&first, &selected).await.is_err());
    let skipped = repo
        .playback_sequence(&second, episodes[0].1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        skipped.episodes,
        [episodes[0].0.item.0, episodes[2].0.item.0]
    );
    assert_eq!(skipped.stop_after, [episodes[0].0.item.0]);
    sqlx::query("UPDATE libraries SET anime_profile=false WHERE id=$1")
        .bind(series.0)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        repo.detail(&first, show).await.unwrap().orderings,
        ["season"]
    );
    assert!(
        repo.playback_sequence(&first, episodes[0].1)
            .await
            .unwrap()
            .is_none()
    );
    // Film aliases are local to the selected available file, including
    // after a folder-only rescan. They must disappear with the opt-in.
    let movie = ItemId::generate();
    let file = Uuid::new_v4();
    sqlx::query("UPDATE libraries SET anime_profile=true WHERE id=$1")
        .bind(films.0)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
                VALUES($1,$2,$3,'movie','/legacy/A.mkv','A.mkv',10)")
        .bind(file).bind(films.0).bind(movie.0).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id)
                VALUES($1,$2,$3,5,'Harbor lights',1)")
        .bind(movie.0).bind(films.0).bind(file).execute(&pool).await.unwrap();
    let release = (
        "/legacy/A.mkv".to_owned(),
        vec!["Minato no Akari".to_owned()],
    );
    library_repo
        .refresh_film_names(films, std::slice::from_ref(&release))
        .await
        .unwrap();
    let query = GlobalSearchRequest::new("Minato no Akari");
    assert_eq!(
        global
            .global_search_media_ids(&query, &first, 0, 10)
            .await
            .unwrap(),
        [ferrex_model::MediaID::Movie(ferrex_model::MovieID(movie.0))]
    );
    assert!(
        off_global
            .global_search_media_ids(&query, &first, 0, 10)
            .await
            .unwrap()
            .is_empty()
    );
    sqlx::query("UPDATE libraries SET anime_profile=false WHERE id=$1")
        .bind(films.0)
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        global
            .global_search_media_ids(&query, &first, 0, 10)
            .await
            .unwrap()
            .is_empty()
    );
    sqlx::query("UPDATE libraries SET anime_profile=true WHERE id=$1")
        .bind(films.0)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE media_files SET is_available=false WHERE id=$1")
        .bind(file)
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        global
            .global_search_media_ids(&query, &first, 0, 10)
            .await
            .unwrap()
            .is_empty()
    );
    sqlx::query("UPDATE media_files SET is_available=true WHERE id=$1")
        .bind(file)
        .execute(&pool)
        .await
        .unwrap();
    library_repo
        .refresh_film_names(films, &[(release.0, vec![])])
        .await
        .unwrap();
    assert!(
        global
            .global_search_media_ids(&query, &first, 0, 10)
            .await
            .unwrap()
            .is_empty()
    );
    enabled.close().await;
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_profile_remote_keeps_the_source_show_order(pool: PgPool) {
    let anime = library(&pool, LibraryFamily::Series).await;
    let regular = library(&pool, LibraryFamily::Series).await;
    let viewer = account(&pool, "remote").await;
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ferrex.catalog_anime='on'")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("UPDATE libraries SET anime_profile=true WHERE id=$1")
        .bind(anime.0)
        .execute(&mut *tx)
        .await
        .unwrap();
    let mut files = Vec::new();
    // Same show. The regular library has episode two. The other copy has
    // a custom order of 3 then 1. Neither episode has a successor in the
    // other library's coordinate system.
    for (scope, numbers) in [(anime, [1_i16, 3]), (regular, [1, 2])] {
        let show = Uuid::new_v4();
        let season = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO series(id,library_id,tmdb_id,title)
                     VALUES($1,$2,17,'Lantern')",
        )
        .bind(show)
        .bind(scope.0)
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query("INSERT INTO season_references(id,series_id,library_id,season_number,tmdb_series_id)
                     VALUES($1,$2,$3,1,17)")
            .bind(season).bind(show).bind(scope.0).execute(&mut *tx).await.unwrap();
        if scope == anime {
            sqlx::query(
                "INSERT INTO profile_series_orders(account_id,series_id,scheme)
                         VALUES($1,$2,'chronological')",
            )
            .bind(viewer.account_id())
            .bind(show)
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        for number in numbers {
            let episode = Uuid::new_v4();
            let file = Uuid::new_v4();
            let name = format!("E{number}.mkv");
            sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
                         VALUES($1,$2,$3,'episode',$4,$5,50)")
                .bind(file).bind(scope.0).bind(episode)
                .bind(format!("/{show}/{name}")).bind(name)
                .execute(&mut *tx).await.unwrap();
            sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id)
                         VALUES($1,$2,$3,$4,1,$5,17)")
                .bind(episode).bind(show).bind(season).bind(file).bind(number)
                .execute(&mut *tx).await.unwrap();
            let evidence = serde_json::json!({
                "sidecar": {"anime":{"chronological": 4-number}}
            });
            sqlx::query("INSERT INTO episode_file_memberships(file_id,episode_id,position,source)
                         VALUES($1,$2,0,$3)")
                .bind(file).bind(episode).bind(evidence).execute(&mut *tx).await.unwrap();
            files.push((episode, number));
        }
    }
    // Test the actual capture query for each source. The final regular
    // episode may still find its ordinary successor in an authorized copy.
    let ids = vec![anime.0, regular.0];
    for (index, expected) in
        [(0, None), (1, Some(0)), (2, Some(3)), (3, Some(1))]
    {
        let (source, number) = files[index];
        let chosen = sqlx::query_as::<_, (Uuid, i16, i16)>(include_str!(
            "../../src/database/repositories/companion/next_episode.sql"
        ))
        .bind(17_i64)
        .bind(1_i16)
        .bind(number)
        .bind(&ids)
        .bind(viewer.account_id())
        .bind(source)
        .bind(false)
        .fetch_optional(&mut *tx)
        .await
        .unwrap();
        assert_eq!(
            chosen.map(|row| row.0),
            expected.map(|i: usize| files[i].0)
        );
    }
}
