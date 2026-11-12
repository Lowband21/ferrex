//! Disposable PostgreSQL proofs for atomic target resolution and exact retries.
use anyhow::Result;
use ferrex_core::{
    database::{
        repositories::{
            content_access::PostgresContentAccessRepository,
            watch_status::PostgresWatchStatusRepository,
        },
        repository_ports::{
            content_access::ContentAccessRepository,
            watch_status::{
                IdentifiedWatchStatusRepository, WatchStatusRepository,
            },
        },
    },
    domain::{content_access::AuthorizedCorpus, watch::*},
    error::MediaError,
};
use ferrex_model::{EpisodeID, MediaID, VideoMediaType};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;
const LIB: Uuid = Uuid::from_u128(0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa);
struct Show {
    id: Uuid,
    season: Uuid,
    specials: Uuid,
    tmdb: i64,
    episodes: Vec<MediaID>,
    unavailable: Uuid,
    special: MediaID,
}
async fn fixture(pool: &PgPool) -> Result<(Uuid, AuthorizedCorpus, Show)> {
    let user = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Bulk fixture')").bind(user).bind(format!("bulk-{user}")).execute(pool).await?;
    let id = Uuid::now_v7();
    let season = Uuid::now_v7();
    let specials = Uuid::now_v7();
    let tmdb = (id.as_u128() % 1_000_000_000 + 1) as i64;
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,$3,'Bulk show')").bind(id).bind(LIB).bind(tmdb).execute(pool).await?;
    for (sid, n) in [(season, 1i16), (specials, 0)] {
        sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,$3,$4,$5)").bind(sid).bind(id).bind(n).bind(tmdb).bind(LIB).execute(pool).await?;
    }
    let mut episodes = Vec::new();
    let mut special = MediaID::Episode(EpisodeID(Uuid::nil()));
    let mut unavailable = Uuid::nil();
    for (s, n, available) in [
        (1i16, 1i16, true),
        (1, 2, true),
        (1, 3, true),
        (1, 4, false),
        (0, 1, true),
    ] {
        let media = Uuid::now_v7();
        let file = Uuid::now_v7();
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,is_available) VALUES($1,$2,$3,'episode',$4,'bulk.mkv',100,$5)").bind(file).bind(LIB).bind(media).bind(format!("/fixture/bulk/{media}.mkv")).bind(available).execute(pool).await?;
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,$5,$6,$7)").bind(media).bind(id).bind(if s==0{specials}else{season}).bind(file).bind(s).bind(n).bind(tmdb).execute(pool).await?;
        if s == 0 {
            special = MediaID::Episode(EpisodeID(media));
        } else if available {
            episodes.push(MediaID::Episode(EpisodeID(media)));
        } else {
            unavailable = media;
        }
    }
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(user)
        .await?;
    Ok((
        user,
        corpus,
        Show {
            id,
            season,
            specials,
            tmdb,
            episodes,
            unavailable,
            special,
        },
    ))
}
fn request(
    scope: BulkWatchScope,
    watched: bool,
    count: u32,
) -> BulkWatchRequest {
    BulkWatchRequest {
        version: 1,
        command_id: Uuid::now_v7(),
        watched,
        scope,
        expected_resolved: Some(count),
    }
}
async fn snapshot(pool: &PgPool, user: Uuid) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT jsonb_build_object('p',(SELECT jsonb_agg(to_jsonb(x) ORDER BY media_uuid) FROM user_watch_progress x WHERE user_id=$1),'c',(SELECT jsonb_agg(to_jsonb(x) ORDER BY media_uuid) FROM user_completed_media x WHERE user_id=$1),'e',(SELECT jsonb_agg(to_jsonb(x) ORDER BY tmdb_series_id,season_number,episode_number) FROM user_episode_state x WHERE user_id=$1),'g',(SELECT jsonb_agg(to_jsonb(x) ORDER BY canonical_media_key) FROM user_global_watch_state x WHERE owner_id=$1),'events',(SELECT jsonb_agg(to_jsonb(x) ORDER BY event_order) FROM watch_events x WHERE owner_id=$1),'receipts',(SELECT jsonb_agg(to_jsonb(x) ORDER BY command_id) FROM watch_command_receipts x WHERE owner_id=$1),'mutations',(SELECT jsonb_agg(to_jsonb(x) ORDER BY canonical_media_key) FROM watch_ordinary_mutations x WHERE owner_id=$1),'sequence',(SELECT sequence FROM catalog_index_watch_sequence WHERE account_id=$1))").bind(user).fetch_one(pool).await?)
}
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn partly_watched_scope_status_specials_and_exact_receipt(
    pool: PgPool,
) -> Result<()> {
    let (owner, _, s) = fixture(&pool).await?;
    // Two permitted libraries carry the same episode coordinates; marking must
    // still resolve three episodes, not count both catalog copies.
    let duplicate_series = Uuid::now_v7();
    let duplicate_season = Uuid::now_v7();
    let duplicate_episode = Uuid::now_v7();
    let duplicate_file = Uuid::now_v7();
    let library_b = Uuid::from_u128(0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb);
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,$3,'Duplicate show')").bind(duplicate_series).bind(library_b).bind(s.tmdb).execute(&pool).await?;
    sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,1,$3,$4)").bind(duplicate_season).bind(duplicate_series).bind(s.tmdb).bind(library_b).execute(&pool).await?;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'episode',$4,'duplicate.mkv',100)").bind(duplicate_file).bind(library_b).bind(duplicate_episode).bind(format!("/fixture/duplicate/{duplicate_file}.mkv")).execute(&pool).await?;
    sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,2,$5)").bind(duplicate_episode).bind(duplicate_series).bind(duplicate_season).bind(duplicate_file).bind(s.tmdb).execute(&pool).await?;
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(owner)
        .await?;
    let repo = PostgresWatchStatusRepository::new(pool.clone());
    repo.mark_media_watched(
        owner,
        *s.episodes[0].as_uuid(),
        VideoMediaType::Episode,
        None,
    )
    .await?;
    repo.update_watch_progress_authorized(
        &corpus,
        &WatchProgressInput {
            media_id: *s.episodes[1].as_uuid(),
            media_type: Some(VideoMediaType::Episode),
            position: 180.,
            duration: 600.,
            last_media_uuid: None,
            validation: WatchProgressValidation::JsonBounds,
        },
    )
    .await?;
    let command = request(BulkWatchScope::Series { id: s.id }, true, 3);
    let preview = repo
        .preview_bulk_watch_authorized(
            &corpus,
            &BulkWatchPreviewRequest {
                version: 1,
                watched: true,
                scope: command.scope.clone(),
            },
        )
        .await?;
    assert_eq!(
        (preview.resolved, preview.changed, preview.unchanged),
        (3, 2, 1)
    );
    let marked = repo.apply_bulk_watch_authorized(&corpus, &command).await?;
    assert_eq!(
        (marked.resolved, marked.changed, marked.unchanged),
        (3, 2, 1)
    );
    let status = repo
        .get_series_watch_status_authorized(&corpus, s.tmdb as u64)
        .await?;
    assert_eq!(
        (status.total_episodes, status.watched, status.in_progress),
        (3, 3, 0)
    );
    assert_eq!(status.seasons[&0].watched, 0);
    assert!(status.next_episode.is_none());
    assert!(!repo.is_media_completed(owner, &s.unavailable).await?);
    assert!(!repo.is_media_completed(owner, s.special.as_uuid()).await?);
    let before = snapshot(&pool, owner).await?;
    sqlx::query("UPDATE catalog_index_watch_sequence SET global_watch_ready=false WHERE account_id=$1").bind(owner).execute(&pool).await?;
    assert_eq!(
        repo.apply_bulk_watch_authorized(&corpus, &command).await?,
        marked,
        "receipt replay precedes new readiness/count preconditions"
    );
    assert_eq!(snapshot(&pool, owner).await?, before);
    let mut reused = command.clone();
    reused.watched = false;
    assert!(
        matches!(repo.apply_bulk_watch_authorized(&corpus,&reused).await,Err(MediaError::Conflict(code)) if code=="watch_command_id_reused")
    );
    sqlx::query("UPDATE catalog_index_watch_sequence SET global_watch_ready=true WHERE account_id=$1").bind(owner).execute(&pool).await?;
    repo.apply_bulk_watch_authorized(
        &corpus,
        &request(BulkWatchScope::Season { id: s.specials }, true, 1),
    )
    .await?;
    assert!(repo.is_media_completed(owner, s.special.as_uuid()).await?);
    let unmarked = repo
        .apply_bulk_watch_authorized(
            &corpus,
            &request(BulkWatchScope::Season { id: s.season }, false, 3),
        )
        .await?;
    assert_eq!((unmarked.changed, unmarked.unchanged), (3, 0));
    let status = repo
        .get_series_watch_status_authorized(&corpus, s.tmdb as u64)
        .await?;
    assert_eq!((status.watched, status.in_progress), (0, 0));
    assert_eq!(status.seasons[&0].watched, 1);
    repo.update_watch_progress_authorized(
        &corpus,
        &WatchProgressInput {
            media_id: *s.episodes[2].as_uuid(),
            media_type: Some(VideoMediaType::Episode),
            position: 120.,
            duration: 600.,
            last_media_uuid: None,
            validation: WatchProgressValidation::JsonBounds,
        },
    )
    .await?;
    let partial_clear = repo
        .apply_bulk_watch_authorized(
            &corpus,
            &request(BulkWatchScope::Season { id: s.season }, false, 3),
        )
        .await?;
    assert_eq!((partial_clear.changed, partial_clear.unchanged), (1, 2));
    assert_eq!(
        repo.get_series_watch_status_authorized(&corpus, s.tmdb as u64)
            .await?
            .in_progress,
        0
    );
    let event:Uuid=sqlx::query_scalar("SELECT event_id FROM watch_events WHERE owner_id=$1 AND command_id=$2 ORDER BY event_order LIMIT 1").bind(owner).bind(command.command_id).fetch_one(&pool).await?;
    assert!(
        matches!(repo.apply_watch_command_authorized(&corpus,&WatchCommandRequest{version:1,command_id:Uuid::now_v7(),command:WatchCommand::Undo{action_id:event}}).await,Err(MediaError::Conflict(c)) if c=="watch_undo_unavailable")
    );
    Ok(())
}
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn failure_after_ordinary_writes_rolls_back_every_projection_and_receipt(
    pool: PgPool,
) -> Result<()> {
    let (owner, corpus, s) = fixture(&pool).await?;
    let repo = PostgresWatchStatusRepository::new(pool.clone());
    let command = request(BulkWatchScope::Series { id: s.id }, true, 3);
    let before = snapshot(&pool, owner).await?;
    sqlx::raw_sql("CREATE FUNCTION fail_bulk_event() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'injected bulk failure'; END $$; CREATE TRIGGER fail_bulk_event BEFORE INSERT ON watch_events FOR EACH ROW EXECUTE FUNCTION fail_bulk_event();").execute(&pool).await?;
    assert!(
        repo.apply_bulk_watch_authorized(&corpus, &command)
            .await
            .is_err()
    );
    assert_eq!(snapshot(&pool, owner).await?, before);
    sqlx::query("DROP TRIGGER fail_bulk_event ON watch_events")
        .execute(&pool)
        .await?;
    assert_eq!(
        repo.apply_bulk_watch_authorized(&corpus, &command)
            .await?
            .changed,
        3
    );
    Ok(())
}
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn selection_bounds_denial_duplicates_and_count_change_reject_without_writes(
    pool: PgPool,
) -> Result<()> {
    let (owner, corpus, s) = fixture(&pool).await?;
    let repo = PostgresWatchStatusRepository::new(pool.clone());
    let before = snapshot(&pool, owner).await?;
    let too_many = request(
        BulkWatchScope::Items {
            ids: vec![s.episodes[0]; 501],
        },
        true,
        1,
    );
    assert!(matches!(
        repo.apply_bulk_watch_authorized(&corpus, &too_many).await,
        Err(MediaError::InvalidMedia(_))
    ));
    let missing = request(
        BulkWatchScope::Items {
            ids: vec![
                s.episodes[0],
                MediaID::Episode(EpisodeID(Uuid::now_v7())),
            ],
        },
        true,
        2,
    );
    assert!(matches!(
        repo.apply_bulk_watch_authorized(&corpus, &missing).await,
        Err(MediaError::NotFound(_))
    ));
    assert!(
        matches!(repo.apply_bulk_watch_authorized(&corpus,&request(BulkWatchScope::Series{id:s.id},true,4)).await,Err(MediaError::Conflict(c)) if c=="watch_bulk_scope_changed")
    );
    assert_eq!(snapshot(&pool, owner).await?, before);
    let unavailable_preview = repo
        .preview_bulk_watch_authorized(
            &corpus,
            &BulkWatchPreviewRequest {
                version: 1,
                watched: true,
                scope: BulkWatchScope::Items {
                    ids: vec![
                        s.episodes[0],
                        MediaID::Episode(EpisodeID(s.unavailable)),
                    ],
                },
            },
        )
        .await?;
    assert_eq!(unavailable_preview.resolved, 1);
    let deduped = repo
        .apply_bulk_watch_authorized(
            &corpus,
            &request(
                BulkWatchScope::Items {
                    ids: vec![s.episodes[0], s.episodes[0], s.episodes[1]],
                },
                true,
                2,
            ),
        )
        .await?;
    assert_eq!((deduped.resolved, deduped.changed), (2, 2));
    Ok(())
}
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn bulk_serializes_with_a_real_playback_observation(
    pool: PgPool,
) -> Result<()> {
    let (_, corpus, s) = fixture(&pool).await?;
    let repo = PostgresWatchStatusRepository::new(pool.clone());
    let device = Uuid::now_v7();
    let binding = repo
        .begin_ordinary_viewing_authorized(
            &corpus,
            device,
            &BeginOrdinaryViewingRequest {
                intent: OrdinaryViewingStartIntent::ReplayFromBeginning,
                command_id: Uuid::now_v7(),
                media_id: s.episodes[0],
                resume_viewing_id: None,
            },
        )
        .await?;
    let observation = OrdinaryViewingObservationRequest {
        command_id: Uuid::now_v7(),
        binding: binding.clone(),
        local_engine_generation: 1,
        event_sequence: 1,
        position_ms: 600_000,
        duration_ms: Some(600_000),
        terminal: OrdinaryViewingTerminal::Eof,
        expected_viewing_revision: binding.revision,
    };
    let bulk = request(BulkWatchScope::Series { id: s.id }, true, 3);
    let (a, b) = tokio::join!(
        repo.observe_ordinary_viewing_authorized(
            &corpus,
            device,
            binding.viewing_id,
            &observation
        ),
        repo.apply_bulk_watch_authorized(&corpus, &bulk)
    );
    a?;
    let receipt = b?;
    assert_eq!(receipt.resolved, 3);
    let status = repo
        .get_series_watch_status_authorized(&corpus, s.tmdb as u64)
        .await?;
    assert_eq!(status.watched, 3);
    assert_eq!(
        repo.apply_bulk_watch_authorized(&corpus, &bulk).await?,
        receipt
    );
    let concurrent = request(BulkWatchScope::Series { id: s.id }, false, 3);
    let (first, retry) = tokio::join!(
        repo.apply_bulk_watch_authorized(&corpus, &concurrent),
        repo.apply_bulk_watch_authorized(&corpus, &concurrent)
    );
    let first = first?;
    assert_eq!(first, retry?);
    assert_eq!(first.changed, 3);
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM watch_events WHERE owner_id=$1 AND command_id=$2",
    )
    .bind(corpus.account_id())
    .bind(concurrent.command_id)
    .fetch_one(&pool)
    .await?;
    let receipts:i64=sqlx::query_scalar("SELECT count(*) FROM watch_command_receipts WHERE owner_id=$1 AND command_id=$2").bind(corpus.account_id()).bind(concurrent.command_id).fetch_one(&pool).await?;
    assert_eq!((events, receipts), (3, 1));
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn hidden_library_targets_never_expand_scope_or_partially_commit(
    pool: PgPool,
) -> Result<()> {
    let (owner, _, s) = fixture(&pool).await?;
    let hidden_series = Uuid::now_v7();
    let hidden_season = Uuid::now_v7();
    let hidden_episode = Uuid::now_v7();
    let hidden_file = Uuid::now_v7();
    let library_b = Uuid::from_u128(0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb);
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,$3,'Hidden show')").bind(hidden_series).bind(library_b).bind(s.tmdb).execute(&pool).await?;
    sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,1,$3,$4)").bind(hidden_season).bind(hidden_series).bind(s.tmdb).bind(library_b).execute(&pool).await?;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'episode',$4,'hidden.mkv',100)").bind(hidden_file).bind(library_b).bind(hidden_episode).bind(format!("/fixture/hidden/{hidden_file}.mkv")).execute(&pool).await?;
    sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,5,$5)").bind(hidden_episode).bind(hidden_series).bind(hidden_season).bind(hidden_file).bind(s.tmdb).execute(&pool).await?;
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1").bind(owner).execute(&pool).await?;
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)").bind(owner).bind(LIB).execute(&pool).await?;
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(owner)
        .await?;
    let repo = PostgresWatchStatusRepository::new(pool.clone());
    let before = snapshot(&pool, owner).await?;
    let denied = request(
        BulkWatchScope::Items {
            ids: vec![
                s.episodes[0],
                MediaID::Episode(EpisodeID(hidden_episode)),
            ],
        },
        true,
        2,
    );
    assert!(matches!(
        repo.apply_bulk_watch_authorized(&corpus, &denied).await,
        Err(MediaError::NotFound(_))
    ));
    assert_eq!(snapshot(&pool, owner).await?, before);
    assert!(matches!(
        repo.apply_bulk_watch_authorized(
            &corpus,
            &request(BulkWatchScope::Series { id: hidden_series }, true, 1)
        )
        .await,
        Err(MediaError::NotFound(_))
    ));
    assert_eq!(
        repo.apply_bulk_watch_authorized(
            &corpus,
            &request(BulkWatchScope::Series { id: s.id }, true, 3)
        )
        .await?
        .resolved,
        3
    );
    let status = repo
        .get_series_watch_status_authorized(&corpus, s.tmdb as u64)
        .await?;
    assert_eq!((status.total_episodes, status.watched), (3, 3));
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM user_completed_media WHERE user_id=$1 AND media_uuid=$2").bind(owner).bind(hidden_episode).fetch_one(&pool).await?,0);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn mixed_movie_and_episode_selection_clears_progress_and_preserves_counts(
    pool: PgPool,
) -> Result<()> {
    let (owner, corpus, s) = fixture(&pool).await?;
    let repo = PostgresWatchStatusRepository::new(pool.clone());
    let movie = Uuid::now_v7();
    let file = Uuid::now_v7();
    let provider = (movie.as_u128() % 1_000_000_000 + 1) as i64;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,'bulk-movie.mkv',100)").bind(file).bind(LIB).bind(movie).bind(format!("/fixture/movie/{file}.mkv")).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,$4,'Bulk movie',1)").bind(movie).bind(LIB).bind(file).bind(provider).execute(&pool).await?;
    repo.update_watch_progress_authorized(
        &corpus,
        &WatchProgressInput {
            media_id: movie,
            media_type: Some(VideoMediaType::Movie),
            position: 120.,
            duration: 600.,
            last_media_uuid: Some(file),
            validation: WatchProgressValidation::JsonBounds,
        },
    )
    .await?;
    let scope = BulkWatchScope::Items {
        ids: vec![
            MediaID::Movie(ferrex_model::MovieID(movie)),
            s.episodes[0],
            MediaID::Movie(ferrex_model::MovieID(movie)),
        ],
    };
    let marked = repo
        .apply_bulk_watch_authorized(&corpus, &request(scope.clone(), true, 2))
        .await?;
    assert_eq!((marked.resolved, marked.changed), (2, 2));
    let state = repo.get_user_watch_state_authorized(&corpus).await?;
    assert!(state.completed.contains(&movie));
    assert!(!state.in_progress.contains_key(&movie));
    assert!(!state.in_progress.contains_key(&file));
    let cleared = repo
        .apply_bulk_watch_authorized(&corpus, &request(scope, false, 2))
        .await?;
    assert_eq!(cleared.changed, 2);
    let state = repo.get_user_watch_state_authorized(&corpus).await?;
    assert!(!state.completed.contains(&movie));
    assert!(!state.in_progress.contains_key(&movie));
    let global:(bool,i64)=sqlx::query_as("SELECT is_watched,completion_count FROM user_global_watch_state WHERE owner_id=$1 AND canonical_media_key=$2").bind(owner).bind(format!("v1:tmdb:movie:{provider}")).fetch_one(&pool).await?;
    assert_eq!(global, (false, 1));
    Ok(())
}
