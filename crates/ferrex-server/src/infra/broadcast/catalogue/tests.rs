use super::*;
use crate::infra::broadcast::{
    disk::tests::temporary,
    wire::{Genre, Options, Programme, Recording},
};

pub(in crate::infra::broadcast) fn sample(
    owner: Uuid,
    source: Uuid,
    kind: Genre,
    id: Uuid,
) -> Job {
    Job {
        owner,
        source,
        identity: id,
        interrupted: false,
        series_rule: false,
        guide_conflict: false,
        prior_status: None,
        recover_media: None,
        played_ms: None,
        options: Options::default(),
        detail: Recording {
            overlaps: Vec::new(),
            id,
            source,
            rule: Uuid::new_v4(),
            channel: Uuid::new_v4(),
            station: "Public 2".into(),
            start: 1_800_000_000,
            end: 1_800_000_300,
            status: Status::Completed,
            shared: false,
            protected: false,
            permanent: false,
            problem: None,
            recover_until: None,
            bytes: 8192,
            duration_ms: 300_000,
            media: None,
            programme: Programme {
                end_inferred: false,
                id: Uuid::new_v4(),
                start: 1_800_000_000,
                end: 1_800_000_300,
                title: "Forest walk".into(),
                subtitle: None,
                description: Some("A day in the woods".into()),
                genre: kind,
                new: Some(true),
                season: (kind == Genre::Series).then_some(2),
                episode: (kind == Genre::Series).then_some(4),
                categories: vec![],
                date: None,
            },
        },
    }
}

#[test]
fn guide_categories_and_exact_dates_survive_independent_of_display_spelling() {
    let a = categories(&[
        "News".into(),
        "news ".into(),
        " ".into(),
        "Drama".into(),
    ]);
    let b = categories(&["dRaMa".into(), "NEWS".into()]);
    assert_eq!(a.len(), 2);
    assert_eq!(a[0]["name"], "News");
    assert_eq!(a[0]["id"], b[1]["id"]);
    assert_eq!(a[1]["id"], b[0]["id"]);
    assert_ne!(a[0]["id"], a[1]["id"]);
    assert_eq!(
        programme_date(Some("19840229")).as_deref(),
        Some("1984-02-29")
    );
    assert_eq!(
        programme_date(Some("2010-03-18")).as_deref(),
        Some("2010-03-18")
    );
    assert!(programme_date(Some("1985")).is_none());
    assert!(programme_date(Some("19850229")).is_none());
}

#[test]
fn only_counters_within_the_same_capture_interval_can_wait_for_a_checkpoint() {
    let id = Uuid::new_v4();
    let mut job = sample(Uuid::new_v4(), Uuid::new_v4(), Genre::Film, id);
    job.detail.status = Status::Recording;
    job.detail.bytes = 0;
    job.detail.duration_ms = 0;
    let mut snapshot = Snapshot::default();
    snapshot.ledger.jobs.insert(id, job.clone());
    job.detail.bytes = 100;
    job.detail.duration_ms = 4_000;
    snapshot.observe(&job);
    assert_ne!(snapshot.ledger.jobs[&id], job);
    snapshot.ledger.jobs.insert(id, job.clone());
    job.detail.duration_ms = 29_900;
    job.detail.bytes = 500;
    snapshot.observe(&job);
    assert_eq!(snapshot.ledger.jobs[&id], job);
    job.detail.problem = Some("signal lost".into());
    snapshot.observe(&job);
    assert_ne!(snapshot.ledger.jobs[&id], job);
    job.detail.problem = None;
    job.detail.duration_ms = 31_000;
    snapshot.observe(&job);
    assert_ne!(snapshot.ledger.jobs[&id], job);
    job.detail.status = Status::Finalizing;
    job.detail.duration_ms = 29_900;
    snapshot.observe(&job);
    assert_ne!(snapshot.ledger.jobs[&id], job);
}

async fn installed(disk: &Disk) -> Result<Uuid> {
    let id = Uuid::new_v4();
    let temp = disk.ensure_capture(id).await?.join("closed");
    tokio::fs::write(&temp, [0u8; 8192]).await?;
    assert!(disk.install(id, Some(&temp)).await?);
    tokio::fs::remove_file(temp).await?;
    Ok(id)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "requires a disposable PostgreSQL administrator connection"]
async fn daily_retention_follows_a_rule_across_restart_and_library_filing(
    pool: PgPool,
) -> Result<()> {
    let (_dir, disk) = temporary();
    let [owner, rule, archive, channel] =
        std::array::from_fn(|_| Uuid::new_v4());
    sqlx::query("INSERT INTO ferrex.users(id,username,display_name) VALUES($1,'reporter','Reporter')")
        .bind(owner).execute(&pool).await?;
    sqlx::query("INSERT INTO ferrex.libraries(id,name,library_type,paths) VALUES($1,'Archive','tvshows','{/series}')")
        .bind(archive).execute(&pool).await?;
    let settings = Settings::parse(
        "[storage]\ndirectory='/dvr'\n[[sources]]\nid='antenna'\nname='Aerial'\nkind='m3u'\nlocation='/config/local.m3u'\nall_users=true",
    )?;
    let source = settings.sources[0].id;
    let mut snapshot = configure(&pool, Some(&settings)).await?;
    let mut ids = vec![];
    let evening = 1_770_663_600;
    let now = evening + 9 * 86_400;
    // Monday through Friday, then Monday and Tuesday.
    for day in [0, 1, 2, 3, 4, 7, 8] {
        let id = installed(&disk).await?;
        ids.push(id);
        let mut job = sample(owner, source, Genre::News, id);
        job.series_rule = true;
        job.options.keep_latest = Some(3);
        job.detail.protected = day == 0;
        // From the same rule, one bulletin was archived automatically.
        job.options.destination = (day == 1).then_some(archive);
        job.detail.rule = rule;
        job.detail.channel = channel;
        job.detail.start = evening + day * 86_400;
        job.detail.end = job.detail.start + 300;
        let programme = &mut job.detail.programme;
        programme.title = "Evening bulletin".into();
        programme.start = job.detail.start;
        programme.end = job.detail.end;
        let mut next = snapshot.ledger.clone();
        next.jobs.insert(id, job);
        commit(
            &pool,
            &disk,
            &mut snapshot,
            next,
            Some(Change::Finish(id, None)),
        )
        .await?;
    }
    let mut snapshot = configure(&pool, Some(&settings)).await?;
    let entry = |i: usize| snapshot.ledger.jobs[&ids[i]].detail.media.unwrap();
    assert_eq!(entry(0).series, entry(6).series);
    assert_ne!(entry(1).series, entry(6).series);
    assert_eq!(entry(1).library, archive);
    assert!(snapshot.ledger.jobs[&ids[1]].detail.permanent);
    let original = entry(2);
    let mut next = snapshot.ledger.clone();
    // No otherwise eligible recording becomes a victim while nobody can
    // reach its library or Trash, even under disk pressure.
    assert!(
        next.expired(&disk.policy, 6 * 8192, true, now, |_| false)
            .is_empty()
    );
    let expired =
        next.expired(&disk.policy, 6 * 8192, false, now, |id| id == source);
    assert_eq!(expired, vec![ids[3], ids[2]]);
    for id in expired {
        next.jobs.get_mut(&id).unwrap().trash(now + 60).unwrap();
    }
    commit(&pool, &disk, &mut snapshot, next, None).await?;
    let visible = |i: usize| {
        sqlx::query_scalar::<_, bool>(
            "SELECT is_available FROM ferrex.media_files WHERE media_id=$1",
        )
        .bind(ids[i])
    };
    for (i, id) in ids.iter().enumerate() {
        assert_eq!(visible(i).fetch_one(&pool).await?, !matches!(i, 2 | 3));
        assert!(disk.final_path(*id).exists());
    }
    let closed = configure(&pool, None).await?;
    assert_eq!(closed.ledger.jobs[&ids[2]].detail.recover_until, None);
    let again = configure(&pool, None).await?;
    assert_eq!(again.revision, closed.revision);
    assert!(disk.final_path(ids[2]).is_file());
    let reopened_at = chrono::Utc::now().timestamp();
    let mut snapshot = configure(&pool, Some(&settings)).await?;
    let until = snapshot.ledger.jobs[&ids[2]].detail.recover_until.unwrap();
    assert!(
        until >= reopened_at + i64::from(settings.storage.trash_hours) * 3600
    );
    assert_eq!(snapshot.revision, closed.revision + 1);
    let mut next = snapshot.ledger.clone();
    next.jobs
        .get_mut(&ids[2])
        .unwrap()
        .restore(until - 1)
        .unwrap();
    commit(&pool, &disk, &mut snapshot, next, None).await?;
    assert_eq!(snapshot.ledger.jobs[&ids[2]].detail.media, Some(original));
    assert!(visible(2).fetch_one(&pool).await?);
    let mut next = snapshot.ledger.clone();
    next.forget(ids[3], until + 1);
    commit(
        &pool,
        &disk,
        &mut snapshot,
        next,
        Some(Change::Expire(ids[3])),
    )
    .await?;
    disk.purge(ids[3]).await?;
    assert!(!disk.final_path(ids[3]).exists());
    assert!(disk.purge(ids[1]).await.is_err());
    assert!(visible(1).fetch_one(&pool).await?);
    let again = snapshot.ledger.expired(
        &disk.policy,
        5 * 8192,
        false,
        now + 120,
        |_| true,
    );
    assert!(again.is_empty());
    for i in [0, 1, 2, 4, 5, 6] {
        assert!(disk.final_path(ids[i]).exists())
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "requires a disposable PostgreSQL administrator connection"]
async fn catalogue_access_history_retention_and_series(
    pool: PgPool,
) -> Result<()> {
    let (_dir, disk) = temporary();
    let [owner, other, films, shows] = std::array::from_fn(|_| Uuid::new_v4());
    sqlx::query("INSERT INTO ferrex.users(id,username,display_name) VALUES($1,'one','One'),($2,'two','Two')")
        .bind(owner).bind(other).execute(&pool).await?;
    sqlx::query("INSERT INTO ferrex.libraries(id,name,library_type,paths) VALUES($1,'Cinema','movies','{/media}'),($2,'Series','tvshows','{/tv}')")
        .bind(films).bind(shows).execute(&pool).await?;
    let config = Settings::parse(&format!(
        "[storage]\ndirectory='/dvr'\n[[sources]]\nid='disk'\nkind='m3u'\nname='Fixture'\nlocation='/test'\nusers=['{owner}']"
    ))?;
    let source = config.sources[0].id;
    let mut snapshot = configure(&pool, Some(&config)).await?;
    let managed_name = sqlx::query_scalar::<_, String>(
        "SELECT name FROM ferrex.libraries WHERE id=$1",
    )
    .bind(home(source, false))
    .fetch_one(&pool)
    .await?;
    assert_eq!(managed_name, "Recordings · Fixture · Films");
    // The non-console API, a restore and a newly added local source
    // use the same database guard. Exercise the boundary while offline.
    configure(&pool, None).await?;
    for root in ["/dvr", "/dvr/.ferrex-dvr-v1", "/dvr/.ferrex-dvr-v1/capture"] {
        let refused = sqlx::query(
            "UPDATE ferrex.libraries SET paths=ARRAY[$1] WHERE id=$2",
        )
        .bind(root)
        .bind(films)
        .execute(&pool)
        .await
        .unwrap_err();
        assert_eq!(
            refused.as_database_error().and_then(|e| e.constraint()),
            Some("catalog_library_roots")
        );
    }
    sqlx::query(
        "UPDATE ferrex.libraries SET paths=ARRAY['/dvr-neighbour'] WHERE id=$1",
    )
    .bind(films)
    .execute(&pool)
    .await?;
    let mut cross = config.clone();
    cross.storage.directory = "/tv/recordings".into();
    assert!(configure(&pool, Some(&cross)).await.is_err());
    configure(&pool, Some(&config)).await?;
    let visible = |actor| {
        sqlx::query_scalar::<_, bool>(
            "SELECT ferrex.content_account_can_read_library($1,$2)",
        )
        .bind(actor)
        .bind(home(source, false))
    };
    assert!(visible(owner).fetch_one(&pool).await?);
    assert!(!visible(other).fetch_one(&pool).await?);
    assert!(destinations(&pool, owner).await?.is_empty());
    let film = installed(&disk).await?;
    let mut next = snapshot.ledger.clone();
    let mut movie = sample(owner, source, Genre::Film, film);
    movie.detail.programme.date = Some("19950812".into());
    movie.detail.programme.categories =
        vec!["Documentary".into(), "DOCUMENTARY".into()];
    next.jobs.insert(film, movie);
    commit(
        &pool,
        &disk,
        &mut snapshot,
        next,
        Some(Change::Finish(film, None)),
    )
    .await?;
    let state = snapshot.ledger.clone();
    assert!(
        commit(
            &pool,
            &disk,
            &mut snapshot,
            state.clone(),
            Some(Change::Retain(film, films))
        )
        .await
        .is_err()
    );
    assert_eq!(configure(&pool, Some(&config)).await?.ledger, state);
    let mut trash = state.clone();
    trash.jobs.get_mut(&film).unwrap().trash(1234).unwrap();
    commit(&pool, &disk, &mut snapshot, trash, None).await?;
    let availability = |id| {
        sqlx::query_scalar::<_, bool>(
            "SELECT is_available FROM ferrex.media_files WHERE media_id=$1",
        )
        .bind(id)
    };
    assert!(!availability(film).fetch_one(&pool).await?);
    let forget = |id| {
        sqlx::query("DELETE FROM ferrex.media_files WHERE media_id=$1").bind(id)
    };
    let blocked = forget(film).execute(&pool).await.unwrap_err();
    assert_eq!(
        blocked
            .as_database_error()
            .and_then(|e| e.code())
            .as_deref(),
        Some("23514")
    );
    let mut restored = snapshot.ledger.clone();
    restored.jobs.get_mut(&film).unwrap().restore(1).unwrap();
    commit(&pool, &disk, &mut snapshot, restored, None).await?;
    assert!(availability(film).fetch_one(&pool).await?);
    sqlx::query("UPDATE ferrex.account_content_policies SET all_libraries=false WHERE account_id=$1")
        .bind(other).execute(&pool).await?;
    sqlx::query("INSERT INTO ferrex.libraries(id,name,library_type,paths) VALUES($1,'Non-local','movies','{}')")
        .bind(Uuid::new_v4()).execute(&pool).await?;
    assert_eq!(destinations(&pool, owner).await?.len(), 2);
    let mut next = snapshot.ledger.clone();
    let episodic = installed(&disk).await?;
    let mut episode = sample(owner, source, Genre::Series, episodic);
    episode.detail.programme.date = Some("2019-09-09".into());
    episode.detail.programme.categories = vec!["Documentary".into()];
    next.jobs.insert(episodic, episode);
    commit(
        &pool,
        &disk,
        &mut snapshot,
        next,
        Some(Change::Finish(episodic, None)),
    )
    .await?;
    // Moving, hiding and restoring an episode also changes the old
    // shelf. A hidden reference remains recoverable, but is not playable.
    let original_series = snapshot.ledger.jobs[&episodic]
        .detail
        .media
        .unwrap()
        .series
        .unwrap();
    let counts = |show: Uuid| {
        sqlx::query_as::<_,(i64,i64)>(
        "SELECT s.number_of_episodes::bigint,m.episode_count::bigint
           FROM ferrex.series_metadata s JOIN ferrex.season_references r ON r.series_id=s.series_id
           JOIN ferrex.season_metadata m ON m.season_id=r.id WHERE s.series_id=$1"
    ).bind(show)
    };
    let sibling_id = installed(&disk).await?;
    let mut sibling = sample(owner, source, Genre::Series, sibling_id);
    sibling.detail.programme.episode = Some(5);
    let mut next = snapshot.ledger.clone();
    next.jobs.insert(sibling_id, sibling);
    commit(
        &pool,
        &disk,
        &mut snapshot,
        next,
        Some(Change::Finish(sibling_id, None)),
    )
    .await?;
    assert_eq!(counts(original_series).fetch_one(&pool).await?, (2, 2));
    let mut next = snapshot.ledger.clone();
    next.jobs.get_mut(&sibling_id).unwrap().trash(3600).unwrap();
    commit(&pool, &disk, &mut snapshot, next, None).await?;
    assert_eq!(counts(original_series).fetch_one(&pool).await?, (1, 1));
    let mut next = snapshot.ledger.clone();
    next.jobs.get_mut(&sibling_id).unwrap().restore(30).unwrap();
    commit(&pool, &disk, &mut snapshot, next, None).await?;
    assert_eq!(counts(original_series).fetch_one(&pool).await?, (2, 2));
    let collection:Uuid = sqlx::query_scalar("INSERT INTO ferrex.collection_definitions(stable_key,title,owner_type,owner_user_id)
        VALUES('recorded-shows','Recorded shows','user',$1) RETURNING id").bind(owner).fetch_one(&pool).await?;
    let original_season = snapshot.ledger.jobs[&episodic]
        .detail
        .media
        .unwrap()
        .season
        .unwrap();
    sqlx::query("INSERT INTO ferrex.collection_manual_memberships(collection_id,item_key,media_type,media_id,position_key)
        VALUES($1,'series:'||$2::uuid,'series',$2,1),($1,'season:'||$3::uuid,'season',$3,2)")
        .bind(collection).bind(original_series).bind(original_season).execute(&pool).await?;
    // The peer catalogue and file reader both use own_files. An
    // edition remains playable here but never becomes a remote offer,
    // even when filed in a library that is shared with another server.
    let local_and_remote = |file: Uuid| {
        sqlx::query_as::<_,(bool, bool)>(
        "SELECT EXISTS (SELECT FROM ferrex.browse_video_files WHERE id=$1 AND is_available),
                EXISTS (SELECT FROM ferrex.own_files WHERE id=$1)"
    ).bind(file).fetch_one(&pool)
    };
    let entries = || {
        sqlx::query_scalar::<_,Uuid>("SELECT media_id FROM ferrex.collection_manual_memberships WHERE collection_id=$1 ORDER BY position_key").bind(collection)
    };
    for (id, destination, kind) in
        [(film, films, 0i16), (episodic, shows, 3i16)]
    {
        let previous = snapshot.ledger.jobs[&id].detail.media.unwrap();
        assert_eq!(local_and_remote(previous.file).await?, (true, false));
        // Indexed subtitles have compound keys including the library.
        for insert in [
            "INSERT INTO ferrex.transcript_processing_status(library_id,media_id,media_type,media_file_id)
             SELECT library_id,media_id,media_type,id FROM ferrex.media_files WHERE id=$1",
            "INSERT INTO ferrex.transcript_sources(library_id,media_id,media_type,media_file_id,source_kind,source_key,stream_index,source_content_hash)
             SELECT library_id,media_id,media_type,id,'embedded','1',1,repeat('0',64) FROM ferrex.media_files WHERE id=$1",
            "INSERT INTO ferrex.transcript_segments(transcript_source_id,library_id,media_id,media_type,media_file_id,cue_index,start_ms,end_ms,cue_text,segment_hash)
             SELECT id,library_id,media_id,media_type,media_file_id,0,0,1000,'You are watching',repeat('0',64)
             FROM ferrex.transcript_sources WHERE media_file_id=$1"
        ] {
            sqlx::query(insert).bind(previous.file).execute(&pool).await?;
        }
        sqlx::query("INSERT INTO ferrex.playback_history(user_id,library_id,media_file_id,title_id,title,plays,converted)
             VALUES($1,$2,$3,$4,'The broadcast','original',false)")
            .bind(owner).bind(previous.library).bind(previous.file).bind(previous.series.unwrap_or(id)).execute(&pool).await?;
        sqlx::query("INSERT INTO ferrex.user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES ($1,$2,$3,80,300,42,42)")
            .bind(owner).bind(id).bind(kind).execute(&pool).await?;
        let next = snapshot.ledger.clone();
        commit(
            &pool,
            &disk,
            &mut snapshot,
            next,
            Some(Change::Retain(id, destination)),
        )
        .await?;
        let item = &snapshot.ledger.jobs[&id].detail;
        let current = item.media.unwrap();
        assert_eq!(previous.item, current.item);
        assert_eq!(previous.file, current.file);
        assert!(item.permanent);
        // Generic metadata refreshes must preserve the broadcast origin,
        // including after moving the edition to a permanent library.
        let scanned:Value=sqlx::query_scalar("UPDATE ferrex.media_files SET technical_metadata=technical_metadata-'broadcast' WHERE id=$1 RETURNING technical_metadata")
            .bind(current.file).fetch_one(&pool).await?;
        assert_eq!(scanned["broadcast"]["recording"], json!(id));
        assert_eq!(local_and_remote(current.file).await?, (true, false));
        let metadata: ferrex_model::MediaFileMetadata =
            serde_json::from_value(scanned)?;
        assert_eq!(metadata.file_size, item.bytes);
        assert!(!disk.reclaimable(id).await);
        assert_eq!(current.library, destination);
        assert_eq!(sqlx::query_as::<_,(Uuid,String)>("SELECT library_id,cue_text FROM ferrex.transcript_segments WHERE media_file_id=$1")
            .bind(current.file).fetch_one(&pool).await?,(destination,"You are watching".into()));
        assert_eq!(sqlx::query_as::<_,(Uuid,Uuid)>("SELECT library_id,title_id FROM ferrex.playback_history WHERE media_file_id=$1")
            .bind(current.file).fetch_one(&pool).await?,(destination,current.series.unwrap_or(id)));
        assert_eq!(sqlx::query_scalar::<_,f32>("SELECT position FROM ferrex.user_watch_progress WHERE user_id=$1 AND media_uuid=$2")
            .bind(owner).bind(id).fetch_one(&pool).await?,80.);
        assert!(
            !sqlx::query_scalar::<_, bool>(
                "SELECT ferrex.broadcast_trash($1,true)"
            )
            .bind(id)
            .fetch_one(&pool)
            .await?
        );
        assert!(
            !sqlx::query_scalar::<_, bool>(
                "SELECT ferrex.broadcast_expire($1)"
            )
            .bind(id)
            .fetch_one(&pool)
            .await?
        );
        assert!(availability(id).fetch_one(&pool).await?);
    }
    assert_eq!(counts(original_series).fetch_one(&pool).await?, (1, 1));
    let series = snapshot.ledger.jobs[&episodic]
        .detail
        .media
        .unwrap()
        .series
        .unwrap();
    let retained_categories = sqlx::query_as::<_, (String, String, String, String, bool)>(
        "SELECT m.release_date::text, e.air_date::text, mg.name, sg.name, mg.genre_id=sg.genre_id
           FROM ferrex.movie_metadata m JOIN ferrex.movie_genres mg USING (movie_id)
           CROSS JOIN ferrex.episode_metadata e JOIN ferrex.episode_references r ON e.episode_id=r.id
           JOIN ferrex.series_genres sg ON sg.series_id=r.series_id
           WHERE m.movie_id=$1 AND e.episode_id=$2"
    ).bind(film).bind(episodic).fetch_all(&pool).await?;
    assert_eq!(
        retained_categories,
        vec![(
            "1995-08-12".into(),
            "2019-09-09".into(),
            "Documentary".into(),
            "Documentary".into(),
            true
        )]
    );
    assert_eq!(sqlx::query_scalar::<_,f32>("SELECT position FROM ferrex.local_episode_progress WHERE series_id=$1 AND user_id=$2")
        .bind(series).bind(owner).fetch_one(&pool).await?,80.);
    assert_eq!(
        entries().fetch_all(&pool).await?,
        vec![original_series, original_season]
    );
    let next = snapshot.ledger.clone();
    commit(
        &pool,
        &disk,
        &mut snapshot,
        next,
        Some(Change::Retain(sibling_id, shows)),
    )
    .await?;
    let new_season = snapshot.ledger.jobs[&episodic]
        .detail
        .media
        .unwrap()
        .season
        .unwrap();
    assert_eq!(entries().fetch_all(&pool).await?, vec![series, new_season]);
    // A later edition cannot overwrite the retained one.
    let duplicate = installed(&disk).await?;
    let mut another = sample(owner, source, Genre::Series, duplicate);
    another.options.destination = Some(shows);
    let mut next = snapshot.ledger.clone();
    next.jobs.insert(duplicate, another);
    commit(
        &pool,
        &disk,
        &mut snapshot,
        next,
        Some(Change::Finish(duplicate, None)),
    )
    .await?;
    assert_ne!(
        snapshot.ledger.jobs[&duplicate]
            .detail
            .media
            .unwrap()
            .series,
        Some(series)
    );
    let blocked = forget(film).execute(&pool).await.unwrap_err();
    assert_eq!(
        blocked
            .as_database_error()
            .and_then(|e| e.code())
            .as_deref(),
        Some("23514")
    );
    // Reset is the most aggressive ordinary scan. No file in the
    // recording mount can be rediscovered via the library's own paths.
    for destination in [films, shows] {
        let mut tx = pool.begin().await?;
        assert!(
            ferrex_core::database::repositories::known_titles::start_over(
                &mut tx,
                ferrex_core::types::LibraryId(destination)
            )
            .await?
        );
        tx.commit().await?;
    }
    for id in [film, episodic, duplicate] {
        assert!(availability(id).fetch_one(&pool).await?);
        assert_eq!(sqlx::query_scalar::<_,Uuid>(
            "SELECT library_id FROM ferrex.content_media_libraries WHERE id=$1"
        ).bind(id).fetch_one(&pool).await?,snapshot.ledger.jobs[&id].detail.media.unwrap().library);
    }
    let disposable = installed(&disk).await?;
    let mut next = snapshot.ledger.clone();
    next.jobs
        .insert(disposable, sample(owner, source, Genre::Film, disposable));
    commit(
        &pool,
        &disk,
        &mut snapshot,
        next,
        Some(Change::Finish(disposable, None)),
    )
    .await?;
    let mut next = snapshot.ledger.clone();
    next.jobs.get_mut(&disposable).unwrap().trash(60).unwrap();
    commit(&pool, &disk, &mut snapshot, next, None).await?;
    let mut next = snapshot.ledger.clone();
    next.forget(disposable, 61);
    commit(
        &pool,
        &disk,
        &mut snapshot,
        next,
        Some(Change::Expire(disposable)),
    )
    .await?;
    assert!(
        availability(disposable)
            .fetch_optional(&pool)
            .await?
            .is_none()
    );
    assert!(availability(film).fetch_one(&pool).await?);
    disk.purge(disposable).await?;
    assert!(!disk.final_path(disposable).exists());
    assert!(disk.purge(film).await.is_err());
    assert_eq!(
        tokio::fs::metadata(disk.final_path(film)).await?.len(),
        8192
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "requires a disposable PostgreSQL administrator connection"]
async fn activating_live_keeps_the_original_provider_login_and_on_demand_access(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::database::repositories::origins::{self, Kind, Wanted};
    let id = Uuid::new_v4();
    let other = Uuid::new_v4();
    let login = b"fixture ciphertext";
    let mut tx = pool.begin().await?;
    for (key, name) in [(id, "One"), (other, "Two")] {
        origins::add(
            &mut tx,
            key,
            Kind::Xtream,
            &Wanted {
                name,
                address: "https://panel.invalid",
                login: Some(login),
                home: false,
                stream_limit: Some(2),
            },
        )
        .await?;
    }
    tx.commit().await?;
    let config = Settings::parse(&format!(
        "[storage]\ndirectory='/dvr'\n[[sources]]\nid='{id}'\nkind='xtream'\nname='One'\nall_users=true"
    ))?;
    let base = origins::find(&pool, id).await?.unwrap();
    assert!(!base.live);
    for active in [true, true, false, true] {
        let mut settings = config.clone();
        settings.sources[0].recordings_only = !active;
        configure(&pool, Some(&settings)).await?;
        let row = origins::find(&pool, id).await?.unwrap();
        assert_eq!(row.live, active);
        assert_eq!(row.revision, base.revision);
        assert_eq!(row.streams(), Some(2));
        assert_eq!(
            origins::login(&pool, id).await?.as_deref(),
            Some(login.as_slice())
        );
        assert!(!origins::find(&pool, other).await?.unwrap().live);
        let uses = sqlx::query_scalar::<_, Vec<String>>(
            "SELECT uses FROM ferrex.origins WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await?;
        if active {
            assert_eq!(uses, ["on_demand", "live"]);
        } else {
            assert_eq!(uses, ["on_demand"]);
        }
    }
    configure(&pool, None).await?;
    assert_eq!(origins::find(&pool, id).await?.unwrap(), base);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "requires a disposable PostgreSQL administrator connection"]
async fn in_flight_grant_changes_never_expand_a_recordings_audience(
    pool: PgPool,
) -> Result<()> {
    use tokio::time::{Duration, timeout};
    let (_dir, disk) = temporary();
    let [owner, other, dest] = std::array::from_fn(|_| Uuid::new_v4());
    sqlx::query("INSERT INTO ferrex.users(id,username,display_name) VALUES($1,'anna','Anna'),($2,'bo','Bo')")
        .bind(owner).bind(other).execute(&pool).await?;
    sqlx::query("UPDATE ferrex.account_content_policies SET all_libraries=false WHERE account_id=$1")
        .bind(other).execute(&pool).await?;
    sqlx::query("INSERT INTO ferrex.libraries(id,name,library_type,paths) VALUES($1,'Films','movies','{/media}')")
        .bind(dest).execute(&pool).await?;
    let config = Settings::parse(&format!(
        "[storage]\ndirectory='/dvr'\n[[sources]]\nid='station'\nkind='m3u'\nname='Station'\nlocation='/tuner'\nusers=['{owner}']"
    ))?;
    let source = config.sources[0].id;
    let mut snapshot = configure(&pool, Some(&config)).await?;
    assert_eq!(destinations(&pool, owner).await?[0].id, dest);

    // A rule was allowed to select Films, but another account may be
    // about to gain access. Publication must neither wait for the editor
    // nor trust the pre-edit snapshot.
    let mut editor = pool.begin().await?;
    sqlx::query("UPDATE ferrex.account_content_policies SET all_libraries=true WHERE account_id=$1")
        .bind(other).execute(&mut *editor).await?;
    let id = installed(&disk).await?;
    let mut movie = sample(owner, source, Genre::Film, id);
    movie.options.destination = Some(dest);
    let mut next = snapshot.ledger.clone();
    next.jobs.insert(id, movie);
    timeout(
        Duration::from_secs(4),
        commit(
            &pool,
            &disk,
            &mut snapshot,
            next,
            Some(Change::Finish(id, None)),
        ),
    )
    .await??;
    let recording = &snapshot.ledger.jobs[&id].detail;
    assert!(!recording.permanent && recording.protected);
    let original = recording.media.unwrap();
    assert_eq!(original.library, home(source, false));
    editor.rollback().await?;

    // Individual filing must also reject a pending grant, including a
    // change with no update to the account's all-libraries flag.
    let mut editor = pool.begin().await?;
    sqlx::query("INSERT INTO ferrex.account_library_grants(account_id,library_id) VALUES($1,$2)")
        .bind(other).bind(dest).execute(&mut *editor).await?;
    let before = snapshot.ledger.clone();
    let retain = Some(Change::Retain(id, dest));
    let result = timeout(
        Duration::from_secs(4),
        commit(&pool, &disk, &mut snapshot, before.clone(), retain),
    )
    .await?;
    assert!(result.is_err());
    assert_eq!(snapshot.ledger, before);
    editor.commit().await?;
    assert!(destinations(&pool, owner).await?.is_empty());
    let other_sees = sqlx::query_scalar::<_,bool>(
        "SELECT ferrex.content_account_can_read_library($1,library_id) FROM ferrex.media_files WHERE id=$2"
    ).bind(other).bind(original.file).fetch_one(&pool).await?;
    assert!(!other_sees);

    sqlx::query(
        "DELETE FROM ferrex.account_library_grants WHERE account_id=$1",
    )
    .bind(other)
    .execute(&pool)
    .await?;
    commit(&pool, &disk, &mut snapshot, before, retain).await?;
    let filed = &snapshot.ledger.jobs[&id].detail;
    assert!(filed.permanent);
    assert_eq!(filed.media.unwrap().library, dest);
    assert_eq!(filed.media.unwrap().file, original.file);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "requires a disposable PostgreSQL administrator connection"]
async fn a_recording_cannot_write_over_an_ordinary_resume_or_a_clear(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        database::{
            repositories::{
                content_access::PostgresContentAccessRepository,
                watch_status::PostgresWatchStatusRepository,
            },
            repository_ports::{
                content_access::ContentAccessRepository,
                watch_status::WatchStatusRepository,
            },
        },
        domain::watch::{WatchProgressInput, WatchProgressValidation},
    };
    let (_dir, disk) = temporary();
    let owner = Uuid::new_v4();
    sqlx::query("INSERT INTO ferrex.users(id,username,display_name) VALUES($1,'walking','Walking')")
        .bind(owner).execute(&pool).await?;
    let config = Settings::parse(
        "[storage]\ndirectory='/dvr'\n[[sources]]\nid='antenna'\nname='Aerial'\nkind='m3u'\nlocation='/config/local.m3u'\nall_users=true",
    )?;
    let access = PostgresContentAccessRepository::new(pool.clone());
    let repository = PostgresWatchStatusRepository::new(pool.clone());
    let mut snapshot = configure(&pool, Some(&config)).await?;
    for kind in [Genre::Film, Genre::Series] {
        let id = installed(&disk).await?;
        let job = sample(owner, config.sources[0].id, kind, id);
        let mut next = snapshot.ledger.clone();
        next.jobs.insert(id, job);
        commit(
            &pool,
            &disk,
            &mut snapshot,
            next,
            Some(Change::Finish(id, None)),
        )
        .await?;
        let file = snapshot.ledger.jobs[&id].detail.media.unwrap().file;
        let corpus = access.resolve_corpus(owner).await?;
        let carry = |at, previous| {
            repository.continue_recording(&corpus, file, at, 300_000, previous)
        };
        let revision = carry(45_000, 0).await?.context("first handoff")?;
        assert!(carry(46_000, 0).await?.is_none(), "duplicate handoff");
        let ordinary = async |position| {
            repository
                .update_watch_progress_authorized(
                    &corpus,
                    &WatchProgressInput {
                        media_id: file,
                        media_type: None,
                        last_media_uuid: None,
                        position,
                        duration: 300.,
                        validation: WatchProgressValidation::JsonBounds,
                    },
                )
                .await
        };
        // The library request wins whether it got the account lock first
        // or second. Use the next expected revision even if the old player
        // managed to report one last position.
        let (old, direct) =
            tokio::join!(carry(60_000, revision), ordinary(150.));
        let revision = old?.unwrap_or(revision);
        direct?;
        assert!(carry(70_000, revision).await?.is_none());
        let saved = || {
            sqlx::query_scalar::<_,f32>(
            "SELECT position FROM ferrex.user_watch_progress WHERE user_id=$1 AND media_uuid=$2"
        ).bind(owner).bind(id).fetch_optional(&pool)
        };
        assert_eq!(saved().await?, Some(150.));
        ordinary(0.).await?;
        assert!(carry(90_000, 0).await?.is_none());
        assert!(saved().await?.is_none());
        configure(&pool, None).await?;
        assert!(carry(100_000, 0).await.is_err());
        snapshot = configure(&pool, Some(&config)).await?;
    }
    Ok(())
}
