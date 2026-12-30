//! Exercise the normal metadata actor and repository with an unconfigured
//! provider. No fixture connects to a live service or a shared media folder.
use super::*;
use crate::{
    application::unit_of_work::AppUnitOfWork,
    database::{
        PostgresDatabase,
        repositories::{
            match_decisions::MatchDecisions,
            watch_status::PostgresWatchStatusRepository,
        },
        repository_ports::watch_status::WatchStatusRepository,
    },
    domain::{
        scan::orchestration::context::{EpisodeHint, EpisodeScanHierarchy},
        watch::{
            BulkWatchRequest, BulkWatchScope, WatchProgressInput,
            WatchProgressValidation,
        },
    },
};
use sqlx::PgPool;
use std::fs;

#[test]
fn catalog_local_video_address_and_name_conflicts() {
    use super::super::super::episode_evidence::EpisodeSidecar;
    let absolute = EpisodeAddress::Absolute { number: 1109 };
    assert_eq!(coordinates(absolute, None).unwrap()[0].number, 1109);
    let range = EpisodeAddress::Numbered {
        season: 2,
        first: 15,
        last: 16,
    };
    let both = coordinates(range, None).unwrap();
    assert_eq!(
        (both[1].season, both[1].number, both[1].tmdb_id),
        (2, 16, None)
    );
    assert!(coordinates(EpisodeAddress::InvalidRange, None).is_err());
    assert!(
        coordinates(EpisodeAddress::Absolute { number: u16::MAX }, None)
            .is_err()
    );
    let claim = EpisodeSidecar {
        season_tmdb_id: Some(14),
        ..Default::default()
    };
    assert!(coordinates(range, Some(&claim)).is_err());
    let claim = EpisodeSidecar {
        local_key: Some("one".into()),
        ..Default::default()
    };
    assert!(coordinates(range, Some(&claim)).is_err());
    let name = Path::new("/Films/First Name/Second Name (2015).mkv");
    let mut said = Said::of_film_name(name, true).unwrap();
    said.also = vec![super::super::super::evidence::Reading {
        title: "Other Name".into(),
        year: None,
        from: Source::Folder,
    }];
    assert!(!usable(Subject::Film, &said));
    let a = LibraryId::new();
    assert_ne!(
        local_id(a, Subject::Film, "/same"),
        local_id(a, Subject::Series, "/same")
    );
    assert_ne!(
        local_id(a, Subject::Film, "/same"),
        local_id(LibraryId::new(), Subject::Film, "/same")
    );
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn catalog_local_video_metadata_and_watch_round_trip(pool: PgPool) {
    let pool = sqlx::postgres::PgPoolOptions::new()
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
    let dir = tempfile::tempdir().unwrap();
    let films = LibraryId::new();
    let shows = LibraryId::new();
    let movie_dir = dir.path().join("Films");
    let show_dir = dir.path().join("Shows");
    for (library, path, kind) in
        [(films, &movie_dir, "movies"), (shows, &show_dir, "tvshows")]
    {
        fs::create_dir_all(path).unwrap();
        sqlx::query("INSERT INTO libraries(id,name,library_type,paths,anime_profile) VALUES($1,$2,$2,ARRAY[$3],true)")
            .bind(library.to_uuid()).bind(kind).bind(path.to_str().unwrap()).execute(&pool).await.unwrap();
    }
    let work = AppUnitOfWork::from_postgres(Arc::new(
        PostgresDatabase::from_pool(pool.clone()),
    ))
    .unwrap();
    let producer = TmdbMetadataActor::new(
        work.media_refs.clone(),
        work.media_files_write.clone(),
        Arc::new(TmdbApiProvider::new()),
        Arc::new(ImageService::new(
            work.media_files_read.clone(),
            work.images.clone(),
            dir.path().join("cache"),
        )),
        Arc::new(MatchDecisions::new(pool.clone())),
    );
    producer.enable_anime_profiles(work.libraries.clone());
    let owner = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,'viewer','Viewer')").bind(owner).execute(&pool).await.unwrap();
    let verdicts =
        crate::database::repositories::match_verdicts::MatchVerdicts::new(
            pool.clone(),
        );
    let pending = MatchDecisions::new(pool.clone());
    let library = work
        .libraries
        .get_library_reference(films.to_uuid())
        .await
        .unwrap();
    let movie = movie_dir.join("[Loom] Harbor Lights (2031) [1080p].mkv");
    fs::write(&movie, b"local film fixture").unwrap();
    fs::write(
        movie.with_extension("ferrex.json"),
        r#"{"title":"Harbor Lights","aliases":["灯台"]}"#,
    )
    .unwrap();
    let path = movie.to_str().unwrap();
    assert!(producer.store_film(&library, path).await.is_err());
    let prior = pending.about(films, path).await.unwrap().unwrap();
    assert_eq!(prior.decision.how, How::Local);
    assert!(
        prior.decision.media_id.is_none() && prior.decision.chosen.is_none()
    );
    let open: i64 =
        sqlx::query_scalar("SELECT count(*) FROM review_open WHERE id=$1")
            .bind(prior.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(open, 1);
    let stale = prior.decided_at.timestamp_micros();
    assert!(producer.store_film(&library, path).await.is_err());
    assert_eq!(
        pending
            .about(films, path)
            .await
            .unwrap()
            .unwrap()
            .decided_at,
        prior.decided_at
    );
    // Knowing the ID is insufficient without this library in the account corpus.
    let stranger = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,'other','Other')")
        .bind(stranger).execute(&pool).await.unwrap();
    sqlx::query("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1")
        .bind(stranger).execute(&pool).await.unwrap();
    assert!(
        !verdicts
            .approve_local(prior.id, stale, stranger)
            .await
            .unwrap()
    );
    fs::write(&movie, b"different local film fixture").unwrap();
    assert!(producer.store_film(&library, path).await.is_err());
    let next = pending.about(films, path).await.unwrap().unwrap();
    assert_ne!(
        prior.decision.said.local_item,
        next.decision.said.local_item
    );
    assert!(
        !verdicts
            .approve_local(prior.id, stale, owner)
            .await
            .unwrap()
    );
    let version = next.decided_at.timestamp_micros();
    assert!(
        verdicts
            .approve_local(next.id, version, owner)
            .await
            .unwrap()
    );
    assert!(
        !verdicts
            .approve_local(next.id, version, owner)
            .await
            .unwrap()
    );
    // If a file changed after approval but before the worker got to it,
    // it needs its own review. Neither old version was ever published.
    fs::write(&movie, b"yet another local film source").unwrap();
    assert!(producer.store_film(&library, path).await.is_err());
    let candidate = pending.about(films, path).await.unwrap().unwrap();
    let listed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM movie_references WHERE library_id=$1",
    )
    .bind(films.to_uuid())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(listed, 0);
    assert!(
        verdicts
            .approve_local(
                candidate.id,
                candidate.decided_at.timestamp_micros(),
                owner
            )
            .await
            .unwrap()
    );
    let first = producer.store_film(&library, path).await.unwrap();
    let MediaID::Movie(film) = first.media_id else {
        panic!("unexpected kind")
    };
    let second = producer
        .store_film(&library, movie.to_str().unwrap())
        .await
        .unwrap();
    assert_eq!(second.media_id, first.media_id);
    assert_eq!(second.analyzed.analysis.tmdb_id_hint, None);
    let read = work.media_refs.get_movie_reference(&film).await.unwrap();
    assert_eq!(read.title.as_str(), "Harbor Lights");
    assert!(
        work.media_refs
            .get_movie_tmdb_id(films, &film)
            .await
            .unwrap()
            .is_none()
    );
    let folder = show_dir.join("Breakwater");
    fs::create_dir_all(&folder).unwrap();
    let root =
        SeriesRootPath::try_from(folder.to_str().unwrap().to_owned()).unwrap();
    let hint = SeriesHint {
        title: "Breakwater".into(),
        slug: None,
        region: None,
        year: None,
    };
    assert!(
        producer
            .resolve_series_from_hint(shows, &root, &hint)
            .await
            .is_err()
    );
    let draft = pending.about(shows, root.as_str()).await.unwrap().unwrap();
    assert!(draft.decision.media_id.is_none());
    let listed: i64 =
        sqlx::query_scalar("SELECT count(*) FROM series WHERE library_id=$1")
            .bind(shows.to_uuid())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(listed, 0);
    let mut planned = draft.decision.clone();
    planned.media_id = planned.said.local_item;
    let unapproved = TmdbMetadataActor::local_series(&planned).unwrap();
    assert!(
        work.media_refs
            .publish_reviewed_series(&unapproved)
            .await
            .is_err()
    );
    assert!(
        work.media_refs
            .store_series_reference(&unapproved)
            .await
            .is_err()
    );
    assert!(
        verdicts
            .approve_local(draft.id, draft.decided_at.timestamp_micros(), owner)
            .await
            .unwrap()
    );
    // An approval cannot override the operator switching the profile off
    // between review and the next scan. The old insertion path cannot be
    // used to mint or update a reviewed title.
    let profile = |enabled: bool| {
        sqlx::query("UPDATE libraries SET anime_profile=$1 WHERE id=$2")
            .bind(enabled)
            .bind(shows.to_uuid())
    };
    profile(false).execute(&pool).await.unwrap();
    assert!(
        work.media_refs
            .publish_reviewed_series(&unapproved)
            .await
            .is_err()
    );
    profile(true).execute(&pool).await.unwrap();
    let title = producer
        .resolve_series_from_hint(shows, &root, &hint)
        .await
        .unwrap();
    assert!(
        work.media_refs
            .store_series_reference(&title)
            .await
            .is_err()
    );
    let again = producer
        .resolve_series_from_hint(shows, &root, &hint)
        .await
        .unwrap();
    assert_eq!(again.id, title.id);
    assert_eq!(title.tmdb_id, 0);
    let series = title.id.to_uuid();
    let mut ids = Vec::new();
    for n in [1, 2, 1] {
        let file = folder.join(format!("Breakwater S01E{n:02}.mkv"));
        let new_file = !file.exists();
        if new_file {
            fs::write(&file, b"episode fixture").unwrap();
        }
        let job = MetadataEnrichJob {
            library_id: shows,
            media_id: MediaID::Episode(EpisodeID::new()),
            variant: VideoMediaType::Episode,
            node: ScanNodeKind::EpisodeFile,
            hierarchy: AnalyzeScanHierarchy::Episode(EpisodeScanHierarchy {
                series_root_path: root.clone(),
                series: SeriesLink::Resolved(SeriesRef {
                    id: title.id,
                    slug: None,
                    title: Some("Breakwater".into()),
                }),
                season: SeasonLink::Number(1),
                episode: EpisodeLink::Hint(EpisodeHint {
                    number: n,
                    title: Some(format!("Chapter {n}")),
                    address: Some(EpisodeAddress::Numbered {
                        season: 1,
                        first: n,
                        last: n,
                    }),
                    sidecar: None,
                }),
                additional_episodes: vec![],
            }),
            path_norm: file.to_str().unwrap().into(),
            fingerprint: MediaFingerprint {
                size: 15,
                ..Default::default()
            },
            scan_reason: ScanReason::BulkSeed,
        };
        if new_file {
            assert!(producer.enrich_episode(job.clone().into()).await.is_err());
            let draft = pending
                .about(shows, file.to_str().unwrap())
                .await
                .unwrap()
                .unwrap();
            assert!(draft.decision.media_id.is_none());
            assert_eq!(draft.decision.said.local_episode_of, Some(series));
            assert!(
                verdicts
                    .approve_local(
                        draft.id,
                        draft.decided_at.timestamp_micros(),
                        owner
                    )
                    .await
                    .unwrap()
            );
        }
        let episode = producer.enrich_episode(job.into()).await.unwrap();
        ids.push(episode.media_id.to_uuid());
    }
    assert_eq!(ids[0], ids[2]);
    assert_ne!(ids[0], ids[1]);
    let written:(i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM match_decisions WHERE how='local' AND chosen IS NULL AND waits_since IS NULL),
              (SELECT count(*) FROM episode_references WHERE tmdb_series_id IS NULL),
              (SELECT count(*) FROM episode_metadata WHERE tmdb_id IS NULL AND series_tmdb_id IS NULL)")
        .fetch_one(&pool).await.unwrap();
    assert_eq!(written, (4, 2, 2));
    let number: i64 =
        sqlx::query_scalar("SELECT local_watch_id FROM series WHERE id=$1")
            .bind(series)
            .fetch_one(&pool)
            .await
            .unwrap();
    let film_number: i64 = sqlx::query_scalar(
        "SELECT local_watch_id FROM movie_references WHERE id=$1",
    )
    .bind(film.to_uuid())
    .fetch_one(&pool)
    .await
    .unwrap();
    let corpus = work.content_access.resolve_corpus(owner).await.unwrap();
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    // A completely unrelated provider episode already has state at these
    // exact numbers. No local read or write may reuse that row.
    sqlx::query("INSERT INTO user_episode_state(user_id,tmdb_series_id,season_number,episode_number,position,duration,last_watched,is_completed)
        VALUES($1,$2,1,1,600,600,1000,true)").bind(owner).bind(number).execute(&pool).await.unwrap();
    let initial = watch.series_watch_by_id(&corpus, series).await.unwrap();
    assert_eq!((initial.watched, initial.total_episodes), (0, 2));
    assert_eq!(
        initial.next_episode.unwrap().playable_media_id,
        Some(ids[0])
    );
    watch
        .update_watch_progress_authorized(
            &corpus,
            &WatchProgressInput {
                media_id: ids[0],
                media_type: Some(VideoMediaType::Episode),
                position: 165.,
                duration: 600.,
                last_media_uuid: None,
                validation: WatchProgressValidation::JsonBounds,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        watch
            .series_watch_by_id(&corpus, series)
            .await
            .unwrap()
            .in_progress,
        1
    );
    let resume = watch
        .get_continue_watching_authorized(&corpus, 6)
        .await
        .unwrap();
    assert_eq!(resume[0].action_target.media_id, ids[0]);
    let compatible = watch.get_continue_watching(owner, 6).await.unwrap();
    assert_eq!(compatible[0].action_target.media_id, ids[0]);
    // Ordinary channel watching and direct Resume are separate projections.
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ferrex.channel_progress='on'")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("UPDATE user_watch_progress SET position=305 WHERE user_id=$1 AND media_uuid=$2")
        .bind(owner).bind(ids[0]).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    let direct:f32=sqlx::query_scalar("SELECT position FROM user_resume_local_episodes WHERE user_id=$1 AND episode_id=$2")
        .bind(owner).bind(ids[0]).fetch_one(&pool).await.unwrap();
    assert_eq!(direct, 165.);
    watch
        .mark_media_watched(owner, ids[0], VideoMediaType::Episode, None)
        .await
        .unwrap();
    let next = watch
        .get_continue_watching_authorized(&corpus, 6)
        .await
        .unwrap();
    assert_eq!(next[0].action_target.media_id, ids[1]);
    watch
        .mark_media_watched(owner, film.to_uuid(), VideoMediaType::Movie, None)
        .await
        .unwrap();
    let request = |scope, watched, count| BulkWatchRequest {
        version: 1,
        command_id: Uuid::now_v7(),
        scope,
        watched,
        expected_resolved: Some(count),
    };
    for watched in [true, false] {
        let input = request(BulkWatchScope::Series { id: series }, watched, 2);
        let changed = watch
            .apply_bulk_watch_authorized(&corpus, &input)
            .await
            .unwrap();
        assert_eq!(changed.resolved, 2);
        let outcome = watch.series_watch_by_id(&corpus, series).await.unwrap();
        assert_eq!(outcome.watched, if watched { 2 } else { 0 });
        assert_eq!(outcome.next_episode.is_none(), watched);
    }
    let state:Vec<(String,bool)>=sqlx::query_as("SELECT canonical_media_key,is_watched FROM user_global_watch_state WHERE owner_id=$1 ORDER BY canonical_media_key")
        .bind(owner).fetch_all(&pool).await.unwrap();
    assert_eq!(
        state,
        vec![
            (format!("v1:local:episode:{number}:1:1"), false),
            (format!("v1:local:episode:{number}:1:2"), false),
            (format!("v1:local:movie:{film_number}"), true)
        ]
    );
    let protected:Vec<(i64,bool)>=sqlx::query_as("SELECT tmdb_series_id,is_completed FROM user_episode_state WHERE user_id=$1")
        .bind(owner).fetch_all(&pool).await.unwrap();
    assert_eq!(protected, vec![(number, true)]);
    // A matching provider number does not adopt its watch key. Local
    // approvals survive rescans, and account access is checked on apply.
    {
        use crate::database::repositories::match_verdicts::attachments::Attachment;
        use crate::domain::scan::actors::provider::evidence::{About, Title};
        let about = About {
            title: Title {
                tmdb_id: film_number as u64,
                name: "Lighthouse".into(),
                original_name: "Beacon".into(),
                poster_path: Some("/still.jpg".into()),
                ..Default::default()
            },
            other_names: vec!["The Long Night".into()],
            minutes: Some(90),
            ..Default::default()
        };
        let link = Attachment::new(
            film_number as u64,
            about,
            Some("At sea.".into()),
            None,
        )
        .unwrap();
        let approval = verdicts
            .approved_title(candidate.id)
            .await
            .unwrap()
            .unwrap();
        assert!(approval.linked.is_none());
        assert_eq!(approval.item, film.to_uuid());
        assert!(
            !verdicts
                .attach(candidate.id, approval.stamp, stranger, Some(&link))
                .await
                .unwrap()
        );
        assert!(
            verdicts
                .attach(candidate.id, approval.stamp, owner, Some(&link))
                .await
                .unwrap()
        );
        assert!(
            !verdicts
                .attach(candidate.id, approval.stamp, owner, None)
                .await
                .unwrap()
        );
        assert_eq!(
            producer.store_film(&library, path).await.unwrap().media_id,
            first.media_id
        );
        let check = || {
            sqlx::query_as::<_,(Option<i64>,Option<String>,bool,bool)>(
            "SELECT m.tmdb_id,m.overview,EXISTS(SELECT FROM profile_film_aliases WHERE movie_id=$1 AND title='The Long Night'),
                 EXISTS(SELECT FROM user_global_watch_state WHERE owner_id=$2 AND canonical_media_key=$3 AND is_watched)
             FROM movie_metadata m WHERE movie_id=$1")
            .bind(film.to_uuid()).bind(owner).bind(format!("v1:local:movie:{film_number}"))
        };
        assert_eq!(
            check().fetch_one(&pool).await.unwrap(),
            (None, Some("At sea.".into()), true, true)
        );
        let again = verdicts
            .approved_title(candidate.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(again.linked, Some(link));
        assert!(
            verdicts
                .attach(candidate.id, again.stamp, owner, None)
                .await
                .unwrap()
        );
        assert_eq!(
            check().fetch_one(&pool).await.unwrap(),
            (None, None, false, true)
        );
    }
    let same: i64 = sqlx::query_scalar("SELECT ferrex.local_subject($1)")
        .bind(series)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(same, number);
    // The same relative name on another root has no authority from
    // the first disk, and approving it doesn't invalidate the first.
    let other_dir = dir.path().join("Other films");
    fs::create_dir_all(&other_dir).unwrap();
    let twin = other_dir.join(movie.file_name().unwrap());
    fs::copy(&movie, &twin).unwrap();
    fs::copy(
        movie.with_extension("ferrex.json"),
        twin.with_extension("ferrex.json"),
    )
    .unwrap();
    sqlx::query(
        "UPDATE libraries SET paths=array_append(paths,$1) WHERE id=$2",
    )
    .bind(other_dir.to_str().unwrap())
    .bind(films.to_uuid())
    .execute(&pool)
    .await
    .unwrap();
    let library = work
        .libraries
        .get_library_reference(films.to_uuid())
        .await
        .unwrap();
    let other_path = twin.to_str().unwrap();
    assert!(producer.store_film(&library, other_path).await.is_err());
    let twin_draft = pending.about(films, other_path).await.unwrap().unwrap();
    assert!(
        verdicts
            .approve_local(
                twin_draft.id,
                twin_draft.decided_at.timestamp_micros(),
                owner
            )
            .await
            .unwrap()
    );
    let other_film = producer.store_film(&library, other_path).await.unwrap();
    assert_ne!(other_film.media_id, first.media_id);
    assert_eq!(
        producer
            .store_film(&library, movie.to_str().unwrap())
            .await
            .unwrap()
            .media_id,
        first.media_id
    );
    let paths:Vec<String>=sqlx::query_scalar("SELECT place FROM match_verdicts WHERE library_id=$1 AND verdict='local' ORDER BY place")
         .bind(films.to_uuid()).fetch_all(&pool).await.unwrap();
    assert_eq!(paths, vec![movie.to_str().unwrap(), other_path]);
    // Profile copies of both a film and an episode use these very same rows.
    for (library, item, episode) in
        [(films, film.to_uuid(), false), (shows, ids[1], true)]
    {
        verify_profile_copy(
            &pool,
            &work,
            owner,
            library.to_uuid(),
            item,
            episode,
        )
        .await;
    }
    // The download test replaced the original source. The release on
    // the other disk remains approved and can still be published.
    assert!(
        producer
            .store_film(&library, movie.to_str().unwrap())
            .await
            .is_err()
    );
    assert_eq!(
        producer
            .store_film(&library, other_path)
            .await
            .unwrap()
            .media_id,
        other_film.media_id
    );
    // The upstream show and its specials season both exist. The extra
    // itself has only a local key and still needs a file-specific vote.
    use super::super::super::episode_evidence::EpisodeSidecar;
    let mut known = title.clone();
    known.id = SeriesID(Uuid::now_v7());
    known.tmdb_id = 1812;
    known.title = SeriesTitle::new("Lighthouse".to_string()).unwrap();
    known.details.name = "Lighthouse".into();
    let MediaID::Series(canonical) = work
        .media_refs
        .store_series_reference(&known)
        .await
        .unwrap()
    else {
        panic!("expected series")
    };
    known.id = canonical;
    producer.store_local_season(&known, 0).await.unwrap();
    let extra = folder.join("Lighthouse S00E1012.mkv");
    fs::write(&extra, b"episode fixture").unwrap();
    let special = |key: &str| MetadataEnrichJob {
        library_id: shows,
        media_id: MediaID::Episode(EpisodeID::new()),
        variant: VideoMediaType::Episode,
        node: ScanNodeKind::EpisodeFile,
        hierarchy: AnalyzeScanHierarchy::Episode(EpisodeScanHierarchy {
            series_root_path: root.clone(),
            series: SeriesLink::Resolved(SeriesRef {
                id: known.id,
                slug: None,
                title: Some("Lighthouse".into()),
            }),
            season: SeasonLink::Number(0),
            episode: EpisodeLink::Hint(EpisodeHint {
                number: 1012,
                title: Some("Interview".into()),
                address: Some(EpisodeAddress::Numbered {
                    season: 0,
                    first: 1012,
                    last: 1012,
                }),
                sidecar: Some(EpisodeSidecar {
                    local_key: Some(key.into()),
                    ..Default::default()
                }),
            }),
            additional_episodes: vec![],
        }),
        path_norm: extra.to_str().unwrap().into(),
        fingerprint: MediaFingerprint {
            size: 15,
            ..Default::default()
        },
        scan_reason: ScanReason::BulkSeed,
    };
    assert!(
        producer
            .enrich_episode(special("director").into())
            .await
            .is_err()
    );
    let draft = pending
        .about(shows, extra.to_str().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        draft.decision.said.local_episode_of,
        Some(known.id.to_uuid())
    );
    assert!(
        verdicts
            .approve_local(draft.id, draft.decided_at.timestamp_micros(), owner)
            .await
            .unwrap()
    );
    assert!(
        producer
            .enrich_episode(special("producer").into())
            .await
            .is_err()
    );
    let second = pending
        .about(shows, extra.to_str().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_ne!(
        second.decision.said.local_item,
        draft.decision.said.local_item
    );
    assert!(
        verdicts
            .approve_local(
                second.id,
                second.decided_at.timestamp_micros(),
                owner
            )
            .await
            .unwrap()
    );
    let linked = producer
        .enrich_episode(special("producer").into())
        .await
        .unwrap();
    let key:String=sqlx::query_scalar("SELECT local_key FROM local_episode_keys WHERE series_id=$1 AND episode_id=$2")
        .bind(known.id.to_uuid()).bind(linked.media_id.to_uuid()).fetch_one(&pool).await.unwrap();
    assert_eq!(key, "producer");
    pool.close().await;
}

async fn verify_profile_copy(
    pool: &PgPool,
    work: &AppUnitOfWork,
    account: Uuid,
    library: Uuid,
    item: Uuid,
    episode: bool,
) {
    use crate::api::types::catalog as wire;
    use crate::database::repositories::catalog::{
        CatalogFeatures, PostgresCatalogRepository,
    };
    use chrono::Utc;
    let file:Uuid=sqlx::query_scalar("SELECT file_id FROM
        (SELECT id,file_id FROM movie_references UNION ALL SELECT id,file_id FROM episode_references) v WHERE id=$1")
        .bind(item).fetch_one(pool).await.unwrap();
    // A newly approved item can have no technical probe yet.
    let path: String =
        sqlx::query_scalar("SELECT file_path FROM media_files WHERE id=$1")
            .bind(file)
            .fetch_one(pool)
            .await
            .unwrap();
    let bytes = fs::metadata(&path).unwrap().len();
    sqlx::query("UPDATE media_files SET technical_metadata=NULL,
               file_size=$2,fingerprint_mtime_ms=NULL,fingerprint_inode=NULL WHERE id=$1")
        .bind(file).bind(bytes as i64).execute(pool).await.unwrap();
    let auth = work.content_access.resolve_corpus(account).await.unwrap();
    let repo = PostgresCatalogRepository::new(pool.clone()).with_features(
        CatalogFeatures {
            anime: true,
            ..Default::default()
        },
    );
    let target = wire::ItemRef {
        library: wire::LibraryId(library),
        item: wire::ItemId(item),
    };
    let request = wire::OpenRequest {
        target,
        edition: Some(wire::EditionId(item)),
        rendition: Some(wire::RenditionId(file)),
        outputs: wire::Outputs {
            video: true,
            audio: true,
            ..Default::default()
        },
        presentation: wire::Presentation::Video,
    };
    assert_eq!(
        repo.open(&auth, &request).await.unwrap().delivery,
        wire::Delivery::FilmTicket
    );
    assert!(
        repo.clone()
            .with_features(CatalogFeatures::default())
            .open_profile_transfer(&auth, &request, |_, _| async {
                panic!("a known duration needs no inspection")
            })
            .await
            .is_err()
    );
    let original = fs::read(&path).unwrap();
    let replaced = std::cell::Cell::new(false);
    let result = repo
        .open_profile_transfer(&auth, &request, |inspected, observed| {
            assert_eq!(inspected, file);
            assert_eq!(observed, std::path::Path::new(&path));
            let mut other = original.clone();
            other.push(1);
            fs::write(observed, other).unwrap();
            replaced.set(true);
            async { Ok(600_000) }
        })
        .await;
    assert!(replaced.get() && result.is_err());
    let escaped: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM profile_video_transfers WHERE file_id=$1)",
    )
    .bind(file)
    .fetch_one(pool)
    .await
    .unwrap();
    assert!(!escaped);
    fs::write(&path, original).unwrap();
    // The lightweight actor uses tiny files. Supply a measured duration
    // for the cached path. The router fixture uses a real video inspector.
    sqlx::query("UPDATE media_files SET technical_metadata=jsonb_build_object('duration',600.0) WHERE id=$1")
        .bind(file).execute(pool).await.unwrap();
    let plan = repo
        .open_profile_transfer(&auth, &request, |_, _| async {
            panic!("a known duration needs no inspection")
        })
        .await
        .unwrap();
    let part = &plan.manifest.parts[0];
    let resource = wire::ResourceRequest {
        target,
        edition: plan.manifest.edition,
        rendition: plan.manifest.rendition,
        part: part.id,
        asset_revision: part.asset_revision,
        manifest_revision: plan.manifest.revision,
        lease_id: plan.lease.as_ref().unwrap().id,
    };
    assert!(repo.profile_resource(&auth, &resource).await.is_err());
    assert!(repo.resource(&auth, &resource).await.is_err());
    let install = Uuid::new_v4();
    let request = wire::OfflineRequest {
        expected: wire::Scope {
            server_id: auth.server_id(),
            account_id: account,
            corpus_revision: auth.corpus_revision(),
            policy_revision: auth.policy_revision(),
        },
        installation: install,
        resource: resource.clone(),
        audio_kbps: None,
    };
    assert!(repo.issue_profile_permit(&auth, &request, 0).await.is_err());
    let permit = repo.issue_profile_permit(&auth, &request, 7).await.unwrap();
    assert_ne!(permit.id, resource.lease_id);
    assert_eq!(permit.expires_ms - permit.issued_ms, 604800000);
    assert!(repo.issue_profile_permit(&auth, &request, 7).await.is_err());
    assert_eq!(
        repo.profile_resource(&auth, &resource)
            .await
            .unwrap()
            .byte_len,
        bytes
    );
    assert!(
        repo.profile_resource(
            &auth,
            &wire::ResourceRequest {
                lease_id: permit.id,
                ..resource.clone()
            }
        )
        .await
        .is_err()
    );
    let mut event = wire::OfflineEvent {
        target,
        installation: install,
        permit: permit.id,
        operation_id: Uuid::new_v4(),
        observed_ms: Utc::now().timestamp_millis().max(permit.issued_ms)
            + 120_000,
        played_ms: 110_000,
        source_ms: 110_000,
        expected_revision: plan.position.as_ref().map_or(0, |p| p.revision),
        write_position: true,
        finished: false,
    };
    assert!(
        repo.profile_event(
            &auth,
            &wire::OfflineEvent {
                installation: Uuid::new_v4(),
                ..event.clone()
            }
        )
        .await
        .is_err()
    );
    assert!(
        repo.profile_event(
            &auth,
            &wire::OfflineEvent {
                observed_ms: permit.expires_ms,
                ..event.clone()
            }
        )
        .await
        .is_err()
    );
    let saved = repo.profile_event(&auth, &event).await.unwrap();
    assert_eq!(saved.revision, Some(event.expected_revision + 1));
    assert_eq!(repo.profile_event(&auth, &event).await.unwrap(), saved);
    assert!(
        repo.profile_event(
            &auth,
            &wire::OfflineEvent {
                source_ms: 111_000,
                ..event.clone()
            }
        )
        .await
        .is_err()
    );
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    let kind = if episode {
        VideoMediaType::Episode
    } else {
        VideoMediaType::Movie
    };
    watch
        .update_watch_progress_authorized(
            &auth,
            &WatchProgressInput {
                media_id: item,
                media_type: Some(kind),
                position: 215.,
                duration: 600.,
                last_media_uuid: None,
                validation: WatchProgressValidation::JsonBounds,
            },
        )
        .await
        .unwrap();
    event.operation_id = Uuid::new_v4();
    event.expected_revision = saved.revision.unwrap();
    event.source_ms = 0;
    event.finished = true;
    assert_eq!(
        repo.profile_event(&auth, &event).await.unwrap().revision,
        None
    );
    let kept:f32=sqlx::query_scalar("SELECT position FROM user_watch_progress WHERE user_id=$1 AND media_uuid=$2")
        .bind(account).bind(item).fetch_one(pool).await.unwrap();
    assert_eq!(kept, 215.);
    let duplicates:i64=sqlx::query_scalar("SELECT count(*) FROM catalog_history WHERE account_id=$1 AND item_id=$2")
        .bind(account).bind(item).fetch_one(pool).await.unwrap();
    assert_eq!(duplicates, 0);
    fs::write(&path, b"changed length, different file").unwrap();
    assert!(repo.profile_resource(&auth, &resource).await.is_err());
    sqlx::query(
        "UPDATE media_files SET updated_at=clock_timestamp() WHERE id=$1",
    )
    .bind(file)
    .execute(pool)
    .await
    .unwrap();
    event.operation_id = Uuid::new_v4();
    assert!(repo.profile_event(&auth, &event).await.is_err());
}

#[test]
fn catalog_review_episode_number_and_id_must_both_agree() {
    use super::super::episode_answer_matches;
    let expected = (2, 1, None);
    assert!(episode_answer_matches(expected, (2, 1, 321)));
    assert!(!episode_answer_matches(expected, (2, 1, 0)));
    assert!(!episode_answer_matches(expected, (3, 1, 321)));
    assert!(!episode_answer_matches(expected, (2, 2, 321)));
    assert!(!episode_answer_matches(expected, (2, 65537, 321)));
    assert!(!episode_answer_matches((0, 1, Some(322)), (0, 1, 321)));
    assert!(episode_answer_matches((0, 1, Some(322)), (0, 1, 322)));
}
