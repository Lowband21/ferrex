//! Ordinary cut-bound watch state, the legacy Resume projections, and the
//! exact same eligibility SQL that feeds native Home.
use anyhow::Result;
use ferrex_core::{
    database::{
        catalog_projection::{publish, stage_next},
        repositories::{
            content_access::PostgresContentAccessRepository,
            watch_status::{OrdinaryEnding, PostgresWatchStatusRepository},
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
use ferrex_model::{EpisodeID, LibraryId, MediaID, MovieID, VideoMediaType};
use sqlx::PgPool;
use uuid::Uuid;

const MOVIES: Uuid = Uuid::from_u128(0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa);
const SERIES: Uuid = Uuid::from_u128(0xcccccccccccccccccccccccccccccccc);
const SHOW: i64 = 24481;

struct Fixture {
    owner: Uuid,
    corpus: AuthorizedCorpus,
    device: Uuid,
    repo: PostgresWatchStatusRepository,
    media: MediaID,
    end: OrdinaryEnding,
}

impl Fixture {
    async fn movie(pool: &PgPool, finish_at_ms: u64) -> Result<Self> {
        Self::movie_with_provider(pool, finish_at_ms, Some(2100)).await
    }

    async fn movie_with_provider(
        pool: &PgPool,
        finish_at_ms: u64,
        tmdb_id: Option<i64>,
    ) -> Result<Self> {
        let media = Uuid::now_v7();
        let file = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
             VALUES($1,$2,$3,'movie','/fixture/watch.mkv','watch.mkv',100)",
        )
        .bind(file)
        .bind(MOVIES)
        .bind(media)
        .execute(pool)
        .await?;
        sqlx::query(
            "INSERT INTO movie_references(id,library_id,file_id,tmdb_id,local_watch_id,title,batch_id)
             VALUES($1,$2,$3,$4,CASE WHEN $4::bigint IS NULL THEN ferrex.local_subject($1) END,'Movie',1)",
        )
        .bind(media)
        .bind(MOVIES)
        .bind(file)
        .bind(tmdb_id)
        .execute(pool)
        .await?;
        Self::new(
            pool,
            MediaID::Movie(MovieID(media)),
            OrdinaryEnding {
                file_id: file,
                revision: Uuid::now_v7(),
                duration_ms: 7_200_000,
                finish_at_ms,
                first_roll_ms: Some(6_600_000),
            },
        )
        .await
    }

    async fn new(
        pool: &PgPool,
        media: MediaID,
        end: OrdinaryEnding,
    ) -> Result<Self> {
        let owner = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO users(id,username,display_name) VALUES ($1,$2,$2)",
        )
        .bind(owner)
        .bind(owner.to_string())
        .execute(pool)
        .await?;
        sqlx::query(
            "INSERT INTO playback_markers(file_id,revision,source_stamp,media_id,duration_ms)
             VALUES($1,$2,'test',$3,$4)",
        )
        .bind(end.file_id)
        .bind(end.revision)
        .bind(media.as_uuid())
        .bind(end.duration_ms as i64)
        .execute(pool)
        .await?;
        let corpus = PostgresContentAccessRepository::new(pool.clone())
            .resolve_corpus(owner)
            .await?;
        Ok(Self {
            owner,
            corpus,
            device: Uuid::now_v7(),
            repo: PostgresWatchStatusRepository::new(pool.clone()),
            media,
            end,
        })
    }

    fn start(&self) -> BeginOrdinaryViewingRequest {
        BeginOrdinaryViewingRequest {
            intent: OrdinaryViewingStartIntent::Resume,
            command_id: Uuid::now_v7(),
            media_id: self.media,
            resume_viewing_id: None,
        }
    }

    async fn begin(&self) -> Result<OrdinaryViewingBinding> {
        Ok(self
            .repo
            .begin_ordinary_with_ending(
                &self.corpus,
                self.device,
                &self.start(),
                &self.end,
            )
            .await?)
    }

    async fn select(
        &self,
        request: &BeginOrdinaryViewingRequest,
        ending: Option<OrdinaryEnding>,
        point: Option<u64>,
    ) -> ferrex_core::error::Result<(OrdinaryViewingBinding, Option<u64>)> {
        self.repo
            .begin_ordinary_for_file(
                &self.corpus,
                self.device,
                request,
                self.end.file_id,
                ending,
                point,
            )
            .await
            .map(|issued| (issued.binding, issued.cue_resume_ms))
    }

    fn sample(
        &self,
        binding: &OrdinaryViewingBinding,
        seq: u64,
        position_ms: u64,
        terminal: OrdinaryViewingTerminal,
    ) -> OrdinaryViewingObservationRequest {
        OrdinaryViewingObservationRequest {
            command_id: Uuid::now_v7(),
            binding: binding.clone(),
            local_engine_generation: 1,
            event_sequence: seq,
            position_ms,
            duration_ms: Some(self.end.duration_ms),
            terminal,
            expected_viewing_revision: binding.revision + seq - 1,
        }
    }

    async fn report(
        &self,
        sample: &OrdinaryViewingObservationRequest,
    ) -> ferrex_core::error::Result<OrdinaryViewingReceipt> {
        self.repo
            .observe_ordinary_viewing_authorized(
                &self.corpus,
                self.device,
                sample.binding.viewing_id,
                sample,
            )
            .await
    }

    async fn global(&self) -> Result<GlobalWatchItem> {
        Ok(self
            .repo
            .query_global_watch_authorized(
                &self.corpus,
                &GlobalWatchQuery {
                    version: GLOBAL_WATCH_VERSION,
                    media_ids: vec![self.media],
                },
            )
            .await?
            .items
            .remove(0))
    }

    async fn last(&self) -> Result<Option<u64>> {
        Ok(self
            .repo
            .last_ordinary_position(
                &self.corpus,
                self.media,
                self.end.file_id,
                self.end.revision,
            )
            .await?)
    }

    async fn state(&self) -> Result<UserWatchState> {
        Ok(self
            .repo
            .get_user_watch_state_authorized(&self.corpus)
            .await?)
    }

    async fn cards(&self) -> Result<Vec<ContinueWatchingItem>> {
        Ok(self
            .repo
            .get_continue_watching_authorized(&self.corpus, 10)
            .await?)
    }

    async fn command(
        &self,
        request: &WatchCommandRequest,
    ) -> Result<WatchCommandResponse> {
        Ok(self
            .repo
            .apply_watch_command_authorized(&self.corpus, request)
            .await?)
    }

    fn finish(&self) -> WatchCommandRequest {
        WatchCommandRequest {
            version: WATCH_COMMAND_VERSION,
            command_id: Uuid::now_v7(),
            command: WatchCommand::MarkWatched {
                media_id: self.media,
                expected_revision: 0,
            },
        }
    }

    async fn undo(&self, action_id: Uuid) -> Result<WatchCommandResponse> {
        self.command(&WatchCommandRequest {
            version: WATCH_COMMAND_VERSION,
            command_id: Uuid::now_v7(),
            command: WatchCommand::Undo { action_id },
        })
        .await
    }

    async fn home(&self, pool: &PgPool) -> Result<Vec<(Uuid, bool, f32)>> {
        let mut connection = pool.acquire().await?;
        while let Some(staged) = stage_next(&mut connection).await? {
            publish(pool, staged).await?;
        }
        let sql = include_str!(
            "../src/database/repositories/indices/home_continue.sql"
        );
        let policy = WatchResumePolicy::from_env();
        Ok(sqlx::query_as(&format!(
            "{sql} SELECT target_id,resume,position FROM continue_items"
        ))
        .bind(self.owner)
        .bind(vec![MOVIES, SERIES])
        .bind(policy.resume_min_position_seconds)
        .bind(policy.resume_min_progress_ratio)
        .bind(policy.resume_min_remaining_seconds)
        .bind(policy.completion_threshold)
        .fetch_all(&mut *connection)
        .await?)
    }
}

use OrdinaryViewingTerminal::{Eof, Heartbeat, Stop};

fn conflict<T: std::fmt::Debug>(
    result: ferrex_core::error::Result<T>,
    expected: &str,
) {
    assert!(
        matches!(&result, Err(MediaError::Conflict(code)) if code == expected),
        "expected {expected}, got {result:?}"
    );
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn a_reissued_unmapped_delivery_knows_if_it_already_counted(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::movie(&pool, 7_185_000).await?;
    let start = f.start();
    let first = f
        .repo
        .begin_ordinary_for_file(
            &f.corpus,
            f.device,
            &start,
            f.end.file_id,
            None,
            None,
        )
        .await?;
    assert!(!first.completion_recorded);
    let receipt = f
        .report(&f.sample(&first.binding, 1, 6_950_000, Heartbeat))
        .await?;
    assert!(receipt.completion_applied);
    let mut rotate = f.start();
    rotate.resume_viewing_id = Some(first.binding.viewing_id);
    for request in [&start, &rotate, &rotate] {
        let current = f
            .repo
            .begin_ordinary_for_file(
                &f.corpus,
                f.device,
                request,
                f.end.file_id,
                None,
                None,
            )
            .await?;
        assert_eq!(current.binding.viewing_id, first.binding.viewing_id);
        assert!(current.completion_recorded);
        assert_eq!(current.item_revision, first.item_revision + 1);
    }
    assert_eq!(f.global().await?.completion_count, 1);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn retries_keep_the_delivery_but_recheck_a_protected_seek(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::movie(&pool, 7_185_000).await?;
    let previous = f.begin().await?;
    f.report(&f.sample(&previous, 1, 7_150_000, Stop)).await?;
    let cached = Some(7_150_001);
    let start = f.start();
    let (active, verified) = f.select(&start, Some(f.end), cached).await?;
    assert_eq!(verified, cached);
    assert_eq!(f.last().await?, Some(7_150_000));

    let newer = f.sample(&active, 1, 7_160_000, Heartbeat);
    let accepted = f.report(&newer).await?;
    let (retry, verified) = f.select(&start, Some(f.end), cached).await?;
    assert_eq!(retry, active);
    assert_eq!(verified, None);
    assert_eq!(f.last().await?, Some(7_160_000));

    // A delivery rotation uses the live engine's position. Even a matching
    // cached point must not direct its seek.
    let mut switch = f.start();
    switch.resume_viewing_id = Some(active.viewing_id);
    let (rotated, verified) =
        f.select(&switch, Some(f.end), Some(7_160_000)).await?;
    assert_eq!(verified, None);
    assert_eq!(rotated.viewing_id, active.viewing_id);
    assert_ne!(rotated.delivery_id, active.delivery_id);
    conflict(
        f.select(&start, Some(f.end), cached).await,
        "watch_receipt_reconcile_required",
    );
    conflict(
        f.report(&f.sample(&active, 2, 7_190_000, Stop)).await,
        "watch_viewing_binding_changed",
    );
    assert_eq!(f.report(&newer).await?, accepted);
    assert_eq!(f.last().await?, Some(7_160_000));
    assert_eq!(f.global().await?.completion_count, 0);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn a_changed_map_cannot_silently_replace_an_explicit_recovery(
    pool: PgPool,
) -> Result<()> {
    let mut f = Fixture::movie(&pool, 7_185_000).await?;
    let start = f.start();
    let (legacy, _) = f.select(&start, None, None).await?;
    // An analysis result arrived after the original command committed.
    let retry = f.select(&start, Some(f.end), Some(7_150_000)).await?;
    assert_eq!(retry, (legacy.clone(), None));
    let mut switch = f.start();
    switch.resume_viewing_id = Some(legacy.viewing_id);
    conflict(
        f.select(&switch, Some(f.end), None).await,
        "watch_viewing_resume_unavailable",
    );
    f.report(&f.sample(&legacy, 1, 600_000, Stop)).await?;

    let start = f.start();
    let (bound, _) = f.select(&start, Some(f.end), None).await?;
    f.report(&f.sample(&bound, 1, 7_150_000, Heartbeat)).await?;
    let mut switch = f.start();
    switch.resume_viewing_id = Some(bound.viewing_id);
    conflict(
        f.select(&start, None, None).await,
        "watch_receipt_reconcile_required",
    );
    conflict(
        f.select(&switch, None, None).await,
        "watch_viewing_resume_unavailable",
    );
    f.end.revision = sqlx::query_scalar(
        "UPDATE playback_markers SET source_stamp='replacement'
         WHERE file_id=$1 RETURNING source_revision",
    )
    .bind(f.end.file_id)
    .fetch_one(&pool)
    .await?;
    conflict(
        f.select(&start, Some(f.end), None).await,
        "watch_receipt_reconcile_required",
    );
    conflict(
        f.select(&switch, Some(f.end), None).await,
        "watch_viewing_resume_unavailable",
    );
    conflict(
        f.report(&f.sample(&bound, 2, 7_190_000, Stop)).await,
        "watch_stale_observation",
    );
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND NOT playback_closed",
    )
    .bind(f.owner)
    .fetch_all(&pool)
    .await?;
    assert_eq!(ids, [bound.viewing_id]);
    let (fresh, verified) =
        f.select(&f.start(), Some(f.end), Some(7_150_000)).await?;
    assert_ne!(fresh.viewing_id, bound.viewing_id);
    assert_eq!(verified, None);
    assert_eq!(f.global().await?.completion_count, 0);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn early_roll_rewind_quality_switch_and_one_receipt(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::movie(&pool, 6_600_000).await?;
    let b = f.begin().await?;
    assert_eq!(f.last().await?, None);
    let first = f.sample(&b, 1, 6_600_000, Heartbeat);
    let receipt = f.report(&first).await?;
    assert!(!receipt.completion_applied && !receipt.playback_closed);
    assert!(f.state().await?.completed.contains(f.media.as_uuid()));
    assert!(f.cards().await?.is_empty());
    assert_eq!(f.last().await?, Some(6_600_000));
    assert_eq!(f.global().await?.completion_count, 0);

    let next = f.begin().await?;
    assert_eq!(next.viewing_id, b.viewing_id);
    assert_ne!(next.delivery_id, b.delivery_id);
    assert!(f.report(&f.sample(&b, 2, 6_610_000, Stop)).await.is_err());
    assert_eq!(f.report(&first).await?, receipt);

    let rewind = f.sample(&next, 1, 6_599_999, Heartbeat);
    f.report(&rewind).await?;
    assert!(!f.state().await?.completed.contains(f.media.as_uuid()));
    assert_eq!(f.cards().await?.len(), 1);
    assert_eq!(f.last().await?, Some(6_599_999));
    let stop = f.sample(&next, 2, 6_630_000, Stop);
    let stopped = f.report(&stop).await?;
    assert!(stopped.completion_applied && stopped.playback_closed);
    assert_eq!(f.report(&stop).await?, stopped);
    assert_eq!(f.last().await?, Some(6_630_000));
    let finish = f.finish();
    let reconciled = f.command(&finish).await?;
    assert_eq!(reconciled.count_delta, 0);
    assert_eq!(reconciled, f.command(&finish).await?);
    assert_eq!(f.global().await?.completion_count, 1);
    let rewatch = f.begin().await?;
    f.report(&f.sample(&rewatch, 1, 600_000, Stop)).await?;
    assert_eq!(f.cards().await?[0].position, 600.);
    assert_eq!(f.global().await?.completion_count, 1);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn replacing_file_bookmarks_only_affects_one_movie_and_viewer(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::movie(&pool, 7_185_000).await?;
    let other = Uuid::now_v7();
    let variant = Uuid::now_v7();
    let unrelated = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,'other','Other')")
        .bind(other)
        .execute(&pool)
        .await?;
    sqlx::query(
        "INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
         VALUES($1,$2,$3,'movie','/fixture/other.mkv','other.mkv',100)",
    )
    .bind(variant)
    .bind(MOVIES)
    .bind(f.media.as_uuid())
    .execute(&pool)
    .await?;
    // A channel can have replaced global progress while these file-keyed
    // direct bookmarks still exist. There is no global DELETE to mirror.
    sqlx::query(
        "INSERT INTO user_resume_movies(user_id,media_uuid,media_type,position,duration,last_watched)
         SELECT viewer, item, 0, 120, 7200, 1
         FROM unnest($1::uuid[]) viewer CROSS JOIN unnest($2::uuid[]) item",
    )
    .bind([f.owner, other].as_slice())
    .bind([f.end.file_id, variant, unrelated].as_slice())
    .execute(&pool)
    .await?;
    sqlx::query(
        "INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,
           last_watched,updated_at,ending_file_id,ending_source_revision)
         VALUES($1,$2,0,7150,7200,2,2,$3,$4)",
    )
    .bind(f.owner)
    .bind(f.media.as_uuid())
    .bind(f.end.file_id)
    .bind(f.end.revision)
    .execute(&pool)
    .await?;
    let rows: Vec<(Uuid, Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT user_id,media_uuid,ending_file_id FROM user_resume_movies WHERE user_id IN ($1,$2)",
    )
    .bind(f.owner)
    .bind(other)
    .fetch_all(&pool)
    .await?;
    assert_eq!(rows.len(), 5);
    assert!(rows.contains(&(f.owner, *f.media.as_uuid(), Some(f.end.file_id))));
    assert!(rows.contains(&(f.owner, unrelated, None)));
    for file in [f.end.file_id, variant, unrelated] {
        assert!(rows.contains(&(other, file, None)));
    }
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn last_minute_survives_the_old_trigger_legacy_writers_and_undo(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::movie(&pool, 7_185_000).await?;
    let b = f.begin().await?;
    let report = f.sample(&b, 1, 7_150_000, Heartbeat);
    let receipt = f.report(&report).await?;
    assert!(!receipt.completion_applied);
    // A duplicate unkeyed path must not reapply its percentage policy.
    f.repo
        .update_watch_progress(
            f.owner,
            &UpdateProgressRequest {
                media_id: *f.media.as_uuid(),
                media_type: VideoMediaType::Movie,
                position: 7150.,
                duration: 7200.,
                episode: None,
                last_media_uuid: None,
            },
        )
        .await?;
    let state = f.state().await?;
    let pending = &state.in_progress[f.media.as_uuid()];
    assert_eq!(pending.position, 7150.);
    assert_eq!(pending.ending_file_id, Some(f.end.file_id));
    assert_eq!(f.cards().await?[0].position, 7150.);
    assert_eq!(f.home(&pool).await?, [(*f.media.as_uuid(), true, 7150.)]);
    let finish = f.finish();
    let marked = f.command(&finish).await?;
    assert_eq!(marked.count_delta, 1);
    assert_eq!(f.command(&finish).await?, marked);
    assert_eq!(f.last().await?, Some(7_150_000));
    let mut switch = f.start();
    switch.resume_viewing_id = Some(b.viewing_id);
    conflict(
        f.select(&switch, Some(f.end), None).await,
        "watch_viewing_resume_unavailable",
    );
    conflict(
        f.report(&f.sample(&b, 2, 7_190_000, Stop)).await,
        "watch_viewing_binding_changed",
    );
    assert_eq!(f.undo(marked.action_id).await?.count_delta, -1);
    assert_eq!(f.last().await?, Some(7_150_000));
    assert_eq!(f.global().await?.completion_count, 0);
    assert_eq!(f.cards().await?[0].position, 7150.);
    assert_eq!(f.home(&pool).await?, [(*f.media.as_uuid(), true, 7150.)]);

    let reopened = f.begin().await?;
    let inside = f.sample(&reopened, 1, 7_184_999, Stop);
    assert!(!f.report(&inside).await?.completion_applied);
    assert_eq!(f.last().await?, Some(7_184_999));
    let resumed = f.begin().await?;
    let final_sample = f.sample(&resumed, 1, 7_185_000, Stop);
    assert!(f.report(&final_sample).await?.completion_applied);
    assert_eq!(f.global().await?.completion_count, 1);
    assert!(f.home(&pool).await?.is_empty());
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn manual_finish_retires_cached_resume_but_keeps_a_deliberate_return(
    pool: PgPool,
) -> Result<()> {
    async fn proof(
        f: &Fixture,
        request: &BeginOrdinaryViewingRequest,
        point: u64,
    ) -> Result<(Option<u64>, Option<u64>)> {
        let issued = f
            .repo
            .begin_ordinary_for_file(
                &f.corpus,
                f.device,
                request,
                f.end.file_id,
                Some(f.end),
                Some(point),
            )
            .await?;
        Ok((issued.cue_resume_ms, issued.cue_last_ms))
    }

    let movie = Fixture::movie(&pool, 7_185_000).await?;
    let (episode, _) = show(&pool).await?;
    for f in [movie, episode] {
        let point = f.end.finish_at_ms - 10_000;
        let binding = f.begin().await?;
        f.report(&f.sample(&binding, 1, point, Stop)).await?;
        assert_eq!(proof(&f, &f.start(), point).await?, (Some(point), None));
        let marked = f.command(&f.finish()).await?;
        assert_eq!(f.last().await?, Some(point));
        let cached = f.start();
        for _ in 0..2 {
            assert_eq!(proof(&f, &cached, point).await?, (None, Some(point)));
        }
        assert_eq!(proof(&f, &cached, point - 1000).await?, (None, None));
        assert_eq!(f.undo(marked.action_id).await?.count_delta, -1);
        assert_eq!(proof(&f, &f.start(), point).await?, (Some(point), None));
        let mut replay = f.start();
        replay.intent = OrdinaryViewingStartIntent::ReplayFromBeginning;
        assert_eq!(proof(&f, &replay, point).await?, (None, None));
        assert_eq!(f.global().await?.completion_count, 0);
    }
    Ok(())
}

async fn age(pool: &PgPool, binding: &OrdinaryViewingBinding) -> Result<()> {
    sqlx::query(
        "UPDATE watch_viewings SET last_report_at=now()-interval '11 minutes'
         WHERE viewing_id=$1",
    )
    .bind(binding.viewing_id)
    .execute(pool)
    .await?;
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn expiry_renews_no_progress_and_rechecks_the_cut(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::movie(&pool, 6_600_000).await?;
    let b = f.begin().await?;
    let receipt = f.report(&f.sample(&b, 1, 6_620_000, Heartbeat)).await?;
    let before = f.global().await?;
    f.repo
        .renew_ordinary_ending(&f.corpus, f.device, &b)
        .await?;
    assert_eq!(before, f.global().await?);
    assert_eq!(f.last().await?, Some(6_620_000));
    let revision: i64 = sqlx::query_scalar(
        "SELECT revision FROM watch_viewings WHERE viewing_id=$1",
    )
    .bind(b.viewing_id)
    .fetch_one(&pool)
    .await?;
    assert_eq!(revision as u64, receipt.viewing_revision);
    assert_eq!(f.repo.expire_ordinary_endings(8).await?, 0);
    age(&pool, &b).await?;
    let mut switch = f.start();
    switch.resume_viewing_id = Some(b.viewing_id);
    conflict(
        f.select(&switch, Some(f.end), None).await,
        "watch_viewing_resume_unavailable",
    );
    conflict(
        f.report(&f.sample(&b, 2, 6_650_000, Stop)).await,
        "watch_stale_observation",
    );
    assert_eq!(f.global().await?, before);
    assert!(
        f.repo
            .renew_ordinary_ending(&f.corpus, f.device, &b)
            .await
            .is_err()
    );
    let (a, b) = tokio::join!(
        f.repo.expire_ordinary_endings(8),
        f.repo.expire_ordinary_endings(8)
    );
    assert_eq!(a? + b?, 1);
    assert_eq!(f.global().await?.completion_count, 1);

    let idle = f.begin().await?;
    f.report(&f.sample(&idle, 1, 6_610_000, Heartbeat)).await?;
    age(&pool, &idle).await?;
    let reopened = f.begin().await?;
    assert_ne!(idle.viewing_id, reopened.viewing_id);
    assert_eq!(f.global().await?.completion_count, 2);
    assert!(
        f.report(&f.sample(&idle, 2, 5_100_000, Stop))
            .await
            .is_err()
    );

    f.report(&f.sample(&reopened, 1, 6_605_000, Heartbeat))
        .await?;
    sqlx::query(
        "UPDATE playback_markers SET source_stamp='other cut' WHERE file_id=$1",
    )
    .bind(f.end.file_id)
    .execute(&pool)
    .await?;
    assert!(
        f.report(&f.sample(&reopened, 2, 6_610_000, Stop))
            .await
            .is_err()
    );
    assert!(f.begin().await.is_err());
    assert_eq!(f.last().await?, None);
    age(&pool, &reopened).await?;
    assert_eq!(f.repo.expire_ordinary_endings(8).await?, 1);
    assert_eq!(f.global().await?.completion_count, 2);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn replacement_counts_only_a_finished_viewing_and_eof_stays_real(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::movie(&pool, 7_185_000).await?;
    let b = f.begin().await?;
    let mut sample = f.sample(&b, 1, 7_187_000, Heartbeat);
    sample.duration_ms = None;
    f.report(&sample).await?;
    let mut request = f.start();
    request.intent = OrdinaryViewingStartIntent::ReplayFromBeginning;
    let replay = f
        .repo
        .begin_ordinary_with_ending(&f.corpus, f.device, &request, &f.end)
        .await?;
    assert_ne!(b.viewing_id, replay.viewing_id);
    assert_eq!(f.global().await?.completion_count, 1);
    f.report(&f.sample(&replay, 1, 7_150_000, Heartbeat))
        .await?;
    age(&pool, &replay).await?;
    assert_eq!(f.repo.expire_ordinary_endings(8).await?, 1);
    assert_eq!(f.cards().await?[0].position, 7150.);
    assert_eq!(f.global().await?.completion_count, 1);
    let fresh = f.begin().await?;
    let terminal = f.sample(&fresh, 1, 7_182_000, Eof);
    assert!(f.report(&terminal).await?.completion_applied);
    assert_eq!(f.last().await?, Some(7_182_000));
    assert_eq!(f.global().await?.completion_count, 2);
    Ok(())
}

async fn show(pool: &PgPool) -> Result<(Fixture, Vec<Uuid>)> {
    let (f, _, episodes) = show_with_provider(pool, Some(SHOW)).await?;
    Ok((f, episodes))
}

async fn show_with_provider(
    pool: &PgPool,
    tmdb_id: Option<i64>,
) -> Result<(Fixture, Uuid, Vec<Uuid>)> {
    let id = Uuid::now_v7();
    let season = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO series(id,library_id,tmdb_id,local_watch_id,title)
         VALUES($1,$2,$3,CASE WHEN $3::bigint IS NULL THEN ferrex.local_subject($1) END,'Series')",
    )
    .bind(id)
    .bind(SERIES)
    .bind(tmdb_id)
    .execute(pool)
    .await?;
    sqlx::query(
        "INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id)
         VALUES($1,$2,1,$3,$4)",
    )
    .bind(season)
    .bind(id)
    .bind(tmdb_id)
    .bind(SERIES)
    .execute(pool)
    .await?;
    let mut episodes = Vec::new();
    let mut files = Vec::new();
    for number in 1..=3i16 {
        let media = Uuid::now_v7();
        let file = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
             VALUES($1,$2,$3,'episode',$4,'episode.mkv',100)",
        )
        .bind(file)
        .bind(SERIES)
        .bind(media)
        .bind(format!("/fixture/episode{number}.mkv"))
        .execute(pool)
        .await?;
        sqlx::query(
            "INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id)
             VALUES($1,$2,$3,$4,1,$5,$6)",
        )
        .bind(media)
        .bind(id)
        .bind(season)
        .bind(file)
        .bind(number)
        .bind(tmdb_id)
        .execute(pool)
        .await?;
        episodes.push(media);
        files.push(file);
    }
    let f = Fixture::new(
        pool,
        MediaID::Episode(EpisodeID(episodes[0])),
        OrdinaryEnding {
            file_id: files[0],
            revision: Uuid::now_v7(),
            duration_ms: 1_500_000,
            finish_at_ms: 1_485_000,
            first_roll_ms: Some(1_425_000),
        },
    )
    .await?;
    Ok((f, id, episodes))
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn local_releases_resume_a_late_scene_and_count_the_return_once(
    pool: PgPool,
) -> Result<()> {
    let movie = Fixture::movie_with_provider(&pool, 7_185_000, None).await?;
    let (episode, series, episodes) = show_with_provider(&pool, None).await?;
    for f in [&movie, &episode] {
        let media = *f.media.as_uuid();
        let late = f.end.finish_at_ms - 10_000;
        let seconds = late as f32 / 1000.;
        let first = f.begin().await?;
        let key = first.canonical_media_key.storage_key();
        assert!(key.starts_with("v1:local:"));
        let stopped = f.report(&f.sample(&first, 1, late, Stop)).await?;
        assert!(stopped.playback_closed && !stopped.completion_applied);
        assert_eq!(f.global().await?.completion_count, 0);
        assert_eq!(f.last().await?, Some(late));
        assert_eq!(f.home(&pool).await?, [(media, true, seconds)]);

        let marked = f.command(&f.finish()).await?;
        assert_eq!(marked.count_delta, 1);
        assert_eq!(f.undo(marked.action_id).await?.count_delta, -1);
        assert_eq!(f.cards().await?[0].position, seconds);
        assert_eq!(
            f.state().await?.in_progress[&media].ending_file_id,
            Some(f.end.file_id)
        );
        if matches!(f.media, MediaID::Episode(_)) {
            let binding: (Uuid, Uuid, bool) = sqlx::query_as(
                "SELECT ending_file_id,ending_source_revision,reached_credits
                 FROM episode_resume_history WHERE user_id=$1 AND episode_id=$2",
            )
            .bind(f.owner)
            .bind(media)
            .fetch_one(&pool)
            .await?;
            assert_eq!(binding, (f.end.file_id, f.end.revision, true));
            let status = f.repo.series_watch_by_id(&f.corpus, series).await?;
            assert_eq!((status.in_progress, status.watched), (1, 0));
            let next = status.next_episode.unwrap();
            assert_eq!(next.playable_media_id, Some(media));
            assert_eq!(next.reason, NextReason::ResumeInProgress);
        }

        let (returned, authorized) =
            f.select(&f.start(), Some(f.end), Some(late)).await?;
        assert_eq!(authorized, Some(late));
        assert_ne!(returned.viewing_id, first.viewing_id);
        let stop = f.sample(&returned, 1, f.end.finish_at_ms, Stop);
        let receipt = f.report(&stop).await?;
        assert!(receipt.playback_closed && receipt.completion_applied);
        assert_eq!(f.report(&stop).await?, receipt);
        assert_eq!(f.global().await?.completion_count, 1);
        assert_eq!(f.last().await?, Some(f.end.finish_at_ms));
        assert!(f.state().await?.completed.contains(&media));
    }
    assert!(movie.home(&pool).await?.is_empty());
    assert_eq!(episode.home(&pool).await?, [(episodes[1], false, 0.)]);
    let status = episode
        .repo
        .series_watch_by_id(&episode.corpus, series)
        .await?;
    assert_eq!((status.in_progress, status.watched), (0, 1));
    assert_eq!(
        status.next_episode.unwrap().playable_media_id,
        Some(episodes[1])
    );
    let provider_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM user_episode_state WHERE user_id=$1",
    )
    .bind(episode.owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(provider_rows, 0);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn clear_and_undo_local_bookmarks_after_a_channel_reset(
    pool: PgPool,
) -> Result<()> {
    async fn revision(pool: &PgPool, owner: Uuid) -> Result<i64> {
        Ok(sqlx::query_scalar(
            "SELECT sequence FROM catalog_index_watch_sequence WHERE account_id=$1",
        )
        .bind(owner)
        .fetch_one(pool)
        .await?)
    }

    let movie = Fixture::movie_with_provider(&pool, 7_185_000, None).await?;
    let (episode, _, _) = show_with_provider(&pool, None).await?;
    for (f, media_type) in [
        (&movie, VideoMediaType::Movie),
        (&episode, VideoMediaType::Episode),
    ] {
        let media = *f.media.as_uuid();
        let late = f.end.finish_at_ms - 10_000;
        let first = f.begin().await?;
        f.report(&f.sample(&first, 1, late, Stop)).await?;

        // A channel can drop shared progress without touching direct Resume.
        let mut progress = UpdateProgressRequest {
            media_id: media,
            media_type,
            position: 0.,
            duration: f.end.duration_ms as f32 / 1000.,
            episode: None,
            last_media_uuid: None,
        };
        let mut tx = pool.begin().await?;
        sqlx::query("SET LOCAL ferrex.channel_progress='on'")
            .execute(&mut *tx)
            .await?;
        f.repo
            .update_watch_progress_in_transaction(&mut tx, f.owner, &progress)
            .await?;
        tx.commit().await?;
        assert!(!f.state().await?.in_progress.contains_key(&media));
        assert_eq!(f.last().await?, Some(late));

        let clear = f
            .command(&WatchCommandRequest {
                version: WATCH_COMMAND_VERSION,
                command_id: Uuid::now_v7(),
                command: WatchCommand::MarkUnwatched {
                    media_id: f.media,
                    expected_revision: 0,
                },
            })
            .await?;
        assert!(f.cards().await?.is_empty());
        assert_eq!(f.last().await?, None);
        let cleared = revision(&pool, f.owner).await?;
        f.undo(clear.action_id).await?;
        let restored = revision(&pool, f.owner).await?;
        assert!(restored > cleared);
        progress.position = late as f32 / 1000.;
        f.repo.update_watch_progress(f.owner, &progress).await?;
        assert_eq!(revision(&pool, f.owner).await?, restored);
        assert_eq!(f.global().await?.completion_count, 0);
        assert_eq!(f.last().await?, Some(late));
        assert_eq!(f.home(&pool).await?, [(media, true, progress.position)]);

        f.repo.clear_watch_progress(f.owner, &media).await?;
        assert!(revision(&pool, f.owner).await? > restored);
        assert_eq!(f.last().await?, None);
        assert!(f.home(&pool).await?.is_empty());
    }
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn bulk_clear_counts_direct_only_late_bookmarks(
    pool: PgPool,
) -> Result<()> {
    let movie = Fixture::movie(&pool, 7_185_000).await?;
    let (local, _, _) = show_with_provider(&pool, None).await?;
    for f in [&movie, &local] {
        let late = f.end.finish_at_ms - 10_000;
        let binding = f.begin().await?;
        f.report(&f.sample(&binding, 1, late, Stop)).await?;
        let mut tx = pool.begin().await?;
        sqlx::query("SET LOCAL ferrex.channel_progress='on'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM user_watch_progress WHERE user_id=$1 AND media_uuid=$2")
            .bind(f.owner)
            .bind(f.media.as_uuid())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        assert_eq!(f.last().await?, Some(late));
        assert_eq!(f.cards().await?.len(), 1);

        let scope = BulkWatchScope::Items { ids: vec![f.media] };
        let preview = f
            .repo
            .preview_bulk_watch_authorized(
                &f.corpus,
                &BulkWatchPreviewRequest {
                    version: 1,
                    watched: false,
                    scope: scope.clone(),
                },
            )
            .await?;
        assert_eq!((preview.resolved, preview.changed), (1, 1));
        let request = BulkWatchRequest {
            version: 1,
            command_id: Uuid::now_v7(),
            watched: false,
            scope,
            expected_resolved: Some(1),
        };
        let result = f
            .repo
            .apply_bulk_watch_authorized(&f.corpus, &request)
            .await?;
        assert_eq!(result.changed, 1);
        assert!(
            result.ordinary_watch_revision > preview.ordinary_watch_revision
        );
        assert_eq!(
            f.repo
                .apply_bulk_watch_authorized(&f.corpus, &request)
                .await?,
            result
        );
        assert!(f.cards().await?.is_empty());
        assert!(f.home(&pool).await?.is_empty());
        assert_eq!(f.last().await?, None);
        assert_eq!(f.global().await?.completion_count, 0);
    }
    Ok(())
}

// Simulate a reviewed link to an older local release. It can retain a
// watched mark after the file disappears, but has no position on this cut.
async fn link_seen_release(
    pool: &PgPool,
    owner: Uuid,
    episode: Option<i64>,
) -> Result<()> {
    let item = Uuid::now_v7();
    let (library, key, target, media) = match episode {
        None => (
            MOVIES,
            "v1:local:movie:81".to_string(),
            "v1:tmdb:movie:2100".to_string(),
            MediaID::Movie(MovieID(item)),
        ),
        Some(n) => (
            SERIES,
            format!("v1:local:episode:82:1:{n}"),
            format!("v1:tmdb:episode:{SHOW}:1:{n}"),
            MediaID::Episode(EpisodeID(item)),
        ),
    };
    sqlx::query(
        "UPDATE catalog_index_watch_sequence SET global_watch_ready=true WHERE account_id=$1",
    )
    .bind(owner)
    .execute(pool)
    .await?;
    sqlx::query(
        "INSERT INTO watch_events(owner_id,event_id,canonical_media_key,media_id,kind,count_contribution,status_contribution)
         VALUES($1,$2,$3,$4,'baseline',1,true)",
    )
    .bind(owner)
    .bind(Uuid::now_v7())
    .bind(&key)
    .bind(serde_json::to_value(media)?)
    .execute(pool)
    .await?;
    sqlx::query(
        "INSERT INTO reviewed_watch_links(library_id,subject_id,item_id,source_key,target_key,episode_id,label,destination)
         VALUES($1,$2,$2,$3,$4,$5,'Earlier edition','Disc')",
    )
    .bind(library)
    .bind(item)
    .bind(&key)
    .bind(&target)
    .bind(episode)
    .execute(pool)
    .await?;
    sqlx::query("SELECT ferrex.refresh_reviewed_watch($1,ARRAY[$2::text])")
        .bind(owner)
        .bind(&key)
        .execute(pool)
        .await?;
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn a_linked_movie_keeps_its_exact_last_minute_even_after_separation(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::movie(&pool, 7_185_000).await?;
    let viewing = f.begin().await?;
    f.report(&f.sample(&viewing, 1, 7_150_000, Stop)).await?;
    link_seen_release(&pool, f.owner, None).await?;
    for linked in [true, false] {
        let state = f.state().await?;
        let id = f.media.as_uuid();
        assert_eq!(state.completed.contains(id), linked);
        assert_eq!(state.in_progress[id].ending_file_id, Some(f.end.file_id));
        assert_eq!(f.global().await?.completion_count, u64::from(linked));
        assert_eq!(f.home(&pool).await?, [(*id, true, 7150.)]);
        assert_eq!(f.last().await?, Some(7_150_000));
        if linked {
            sqlx::query("DELETE FROM reviewed_watch_links WHERE library_id=$1")
                .bind(MOVIES)
                .execute(&pool)
                .await?;
        }
    }
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn a_link_can_change_next_up_without_displacing_a_real_return(
    pool: PgPool,
) -> Result<()> {
    let (f, episodes) = show(&pool).await?;
    let viewing = f.begin().await?;
    f.report(&f.sample(&viewing, 1, 1_470_000, Stop)).await?;
    link_seen_release(&pool, f.owner, Some(1)).await?;
    link_seen_release(&pool, f.owner, Some(2)).await?;

    // Both badges are on. Only the first episode has an actual stop.
    let status = f
        .repo
        .get_series_watch_status_authorized(&f.corpus, SHOW as u64)
        .await?;
    assert_eq!(status.watched, 2);
    assert_target(&pool, &f, episodes[0], true, 1470.).await?;
    let point = Some(1_470_000);
    let (resumed, verified) = f.select(&f.start(), Some(f.end), point).await?;
    assert_eq!(verified, point);
    let closed = f.report(&f.sample(&resumed, 1, 1_485_000, Stop)).await?;
    assert!(closed.completion_applied);

    // Skip episode two only while its reviewed link supplies a watched mark.
    assert_target(&pool, &f, episodes[2], false, 0.).await?;
    assert_eq!(f.global().await?.completion_count, 2);
    sqlx::query("DELETE FROM reviewed_watch_links WHERE library_id=$1")
        .bind(SERIES)
        .execute(&pool)
        .await?;
    assert_target(&pool, &f, episodes[1], false, 0.).await?;
    assert_eq!(f.global().await?.completion_count, 1);
    Ok(())
}

async fn assert_target(
    pool: &PgPool,
    f: &Fixture,
    expected: Uuid,
    resume: bool,
    position: f32,
) -> Result<()> {
    let row = &f.cards().await?[0];
    assert_eq!(row.media_id, expected);
    assert_eq!(row.position, position);
    let library = f
        .repo
        .get_library_series_continue_watching(f.owner, LibraryId(SERIES), 10)
        .await?;
    assert_eq!(library[0].action_episode_id, Some(expected));
    let status = f
        .repo
        .get_series_watch_status_authorized(&f.corpus, SHOW as u64)
        .await?;
    let next = status.next_episode.unwrap();
    assert_eq!(next.playable_media_id, Some(expected));
    assert_eq!(next.reason == NextReason::ResumeInProgress, resume);
    let direct = f
        .repo
        .get_next_episode(f.owner, SHOW as u64)
        .await?
        .unwrap();
    assert_eq!(direct.playable_media_id, Some(expected));
    assert_eq!(f.home(pool).await?, [(expected, resume, position)]);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn later_finish_displaces_both_selectors_but_keeps_the_bookmark(
    pool: PgPool,
) -> Result<()> {
    let (f, episodes) = show(&pool).await?;
    let b = f.begin().await?;
    assert!(
        !f.report(&f.sample(&b, 1, 1_470_000, Stop))
            .await?
            .completion_applied
    );
    assert_target(&pool, &f, episodes[0], true, 1470.).await?;
    sqlx::query(
        "INSERT INTO user_episode_state(user_id,tmdb_series_id,season_number,episode_number,
                                         position,duration,last_watched,is_completed,last_media_uuid)
         SELECT user_id,tmdb_series_id,1,2,5,1500,last_watched+1000,false,$2
         FROM user_episode_state WHERE user_id=$1 AND episode_number=1",
    )
    .bind(f.owner)
    .bind(episodes[1])
    .execute(&pool)
    .await?;
    assert_target(&pool, &f, episodes[0], true, 1470.).await?;
    sqlx::query(
        "UPDATE user_episode_state SET is_completed=true,position=1500
         WHERE user_id=$1 AND episode_number=2",
    )
    .bind(f.owner)
    .execute(&pool)
    .await?;
    assert_target(&pool, &f, episodes[2], false, 0.).await?;
    assert_eq!(f.state().await?.in_progress[&episodes[0]].position, 1470.);
    assert_eq!(f.global().await?.completion_count, 0);

    // With a map, don't displace before the first actual roll. With no
    // map, require both 85% and at most three minutes remaining.
    let sequence =
        "SELECT sequence FROM catalog_index_watch_sequence WHERE account_id=$1";
    let mut stamp: i64 = sqlx::query_scalar(sequence)
        .bind(f.owner)
        .fetch_one(&pool)
        .await?;
    for (position, duration, roll, displaced) in [
        (1410., 1500., Some(false), false),
        (1410., 1500., Some(true), true),
        (1410., 1500., Some(false), false),
        (1410., 1500., None, true),
        (2484., 2700., None, false),
        (480., 600., None, false),
    ] {
        sqlx::query(
            "UPDATE user_episode_state SET position=$2,duration=$3,reached_credits=$4,
                    ending_file_id=CASE WHEN $4::bool IS NULL THEN NULL ELSE $5 END,
                    ending_source_revision=CASE WHEN $4::bool IS NULL THEN NULL ELSE $6 END
             WHERE user_id=$1 AND episode_number=1",
        )
        .bind(f.owner)
        .bind(position as f32)
        .bind(duration as f32)
        .bind(roll)
        .bind(f.end.file_id)
        .bind(f.end.revision)
        .execute(&pool)
        .await?;
        let newer: i64 = sqlx::query_scalar(sequence)
            .bind(f.owner)
            .fetch_one(&pool)
            .await?;
        assert!(
            newer > stamp,
            "Home must invalidate a changed Resume target"
        );
        stamp = newer;
        if displaced {
            assert_target(&pool, &f, episodes[2], false, 0.).await?;
        } else {
            assert_target(&pool, &f, episodes[0], true, position as f32)
                .await?;
        }
    }
    sqlx::query(
        "UPDATE user_episode_state SET position=1410,duration=1500,last_watched=last_watched+2000
         WHERE user_id=$1 AND episode_number=1",
    )
    .bind(f.owner)
    .execute(&pool)
    .await?;
    assert_target(&pool, &f, episodes[0], true, 1410.).await?;
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn delayed_percentage_stop_cannot_clear_a_newer_cut_on_another_device(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::movie(&pool, 7_185_000).await?;
    let other = Uuid::now_v7();
    let legacy = f
        .repo
        .begin_ordinary_viewing_authorized(&f.corpus, other, &f.start())
        .await?;
    let earlier = f.sample(&legacy, 1, 3_600_000, Heartbeat);
    let first = f
        .repo
        .observe_ordinary_viewing_authorized(
            &f.corpus,
            other,
            legacy.viewing_id,
            &earlier,
        )
        .await?;
    let mapped = f.begin().await?;
    f.report(&f.sample(&mapped, 1, 7_150_000, Heartbeat))
        .await?;

    // Retrying the first receipt is harmless. A delayed 96% Stop from
    // the earlier device earns its own credit without superseding Resume.
    assert_eq!(
        f.repo
            .observe_ordinary_viewing_authorized(
                &f.corpus,
                other,
                legacy.viewing_id,
                &earlier,
            )
            .await?,
        first
    );
    let stop = f.sample(&legacy, 2, 6_912_000, Stop);
    let late = f
        .repo
        .observe_ordinary_viewing_authorized(
            &f.corpus,
            other,
            legacy.viewing_id,
            &stop,
        )
        .await?;
    assert!(late.completion_applied && late.playback_closed);
    assert_eq!(late.ordinary_watch_revision, 0);
    assert_eq!(
        f.repo
            .observe_ordinary_viewing_authorized(
                &f.corpus,
                other,
                legacy.viewing_id,
                &stop,
            )
            .await?,
        late
    );
    assert_eq!(f.last().await?, Some(7_150_000));
    assert_eq!(f.cards().await?[0].position, 7150.);
    assert_eq!(f.global().await?.completion_count, 1);
    assert!(
        f.report(&f.sample(&mapped, 2, 7_185_000, Stop))
            .await?
            .completion_applied
    );
    assert_eq!(f.global().await?.completion_count, 2);
    Ok(())
}

// Alternate between two real device bindings on the same account. A
// start without an observation must never seize an existing Resume card.
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn overlapping_mapped_episodes_keep_the_newest_active_position(
    pool: PgPool,
) -> Result<()> {
    let (mut f, _) = show(&pool).await?;
    let left = f.device;
    let first = f.begin().await?;
    f.report(&f.sample(&first, 1, 310_000, Heartbeat)).await?;
    let right = Uuid::now_v7();
    f.device = right;
    let request = f.start();
    let (second, _) = f.select(&request, Some(f.end), None).await?;
    f.device = left;
    f.report(&f.sample(&first, 2, 350_000, Heartbeat)).await?;
    assert_eq!(f.last().await?, Some(350_000));
    f.device = right;
    // Retrying a start does not mint a new delivery or reset its marker guard.
    assert_eq!(f.select(&request, Some(f.end), None).await?.0, second);
    let active = f.report(&f.sample(&second, 1, 189_000, Heartbeat)).await?;
    f.device = left;
    f.repo
        .renew_ordinary_ending(&f.corpus, left, &first)
        .await?;
    let early = f.report(&f.sample(&first, 3, 800_000, Heartbeat)).await?;
    assert_eq!(early.ordinary_watch_revision, 0);
    assert_eq!(f.last().await?, Some(189_000));
    let final_sample = f.sample(&first, 4, f.end.finish_at_ms, Stop);
    let closed = f.report(&final_sample).await?;
    assert!(closed.playback_closed && closed.completion_applied);
    assert_eq!(closed.ordinary_watch_revision, 0);
    assert_eq!(f.report(&final_sample).await?, closed);
    assert_eq!(f.last().await?, Some(189_000));
    assert_eq!(f.cards().await?[0].position, 189.);
    assert_eq!(f.global().await?.completion_count, 1);
    f.device = right;
    let done = f
        .report(&f.sample(&second, 2, f.end.finish_at_ms, Stop))
        .await?;
    assert!(done.completion_applied);
    assert_eq!(
        done.ordinary_watch_revision,
        active.ordinary_watch_revision + 1
    );
    assert_eq!(f.global().await?.completion_count, 2);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn overlapping_percentage_viewings_retire_without_replacing_the_return(
    pool: PgPool,
) -> Result<()> {
    let mut f = Fixture::movie(&pool, 7_185_000).await?;
    let home = f.device;
    let (first, _) = f.select(&f.start(), None, None).await?;
    f.report(&f.sample(&first, 1, 700_000, Heartbeat)).await?;
    f.device = Uuid::now_v7();
    let (second, _) = f.select(&f.start(), None, None).await?;
    let closed = f.report(&f.sample(&second, 1, 450_000, Stop)).await?;
    assert!(closed.playback_closed);
    f.device = home;
    let late = f.report(&f.sample(&first, 2, 990_000, Stop)).await?;
    assert!(late.playback_closed);
    assert_eq!(late.ordinary_watch_revision, 0);
    assert_eq!(f.cards().await?[0].position, 450.);
    assert_eq!(f.global().await?.completion_count, 0);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn overlapping_marker_expiry_records_credit_without_changing_a_newer_percentage_bookmark(
    pool: PgPool,
) -> Result<()> {
    let mut f = Fixture::movie(&pool, 7_185_000).await?;
    let binding = f.begin().await?;
    f.report(&f.sample(&binding, 1, f.end.finish_at_ms, Heartbeat))
        .await?;
    // The watcher ran long enough to earn a completion. The expiry
    // worker has yet to sweep its last sample when another device stops.
    let prior = f.device;
    age(&pool, &binding).await?;
    f.device = Uuid::now_v7();
    let (other, _) = f.select(&f.start(), None, None).await?;
    f.report(&f.sample(&other, 1, 1_140_000, Stop)).await?;
    f.device = prior;
    conflict(
        f.repo
            .renew_ordinary_ending(&f.corpus, prior, &binding)
            .await,
        "watch_stale_observation",
    );
    conflict(
        f.report(&f.sample(&binding, 2, 2_000_000, Stop)).await,
        "watch_stale_observation",
    );
    assert_eq!(f.repo.expire_ordinary_endings(8).await?, 1);
    assert_eq!(f.repo.expire_ordinary_endings(8).await?, 0);
    assert_eq!(f.cards().await?[0].position, 1140.);
    assert_eq!(f.global().await?.completion_count, 1);
    Ok(())
}

// Each test process reads a single server configuration. Leave parallel
// callers on their usual policy while exercising one above the old 95%.
#[test]
fn higher_fallback_keeps_unmarked_progress() -> Result<()> {
    let output = std::process::Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "late_percentage_stop_and_undo",
            "--ignored",
            "--nocapture",
        ])
        .env(FERREX_WATCH_COMPLETION_THRESHOLD_ENV, "0.98")
        .env(FERREX_WATCH_RESUME_MIN_REMAINING_SECONDS_ENV, "60")
        .output()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
#[ignore = "higher_fallback_keeps_unmarked_progress runs with an isolated policy"]
async fn late_percentage_stop_and_undo(pool: PgPool) -> Result<()> {
    let f = Fixture::movie(&pool, 6_600_000).await?;
    // No file selector. The configured threshold applies even when there
    // happens to be an early roll on one of the available editions.
    let first = f
        .repo
        .begin_ordinary_viewing_authorized(&f.corpus, f.device, &f.start())
        .await?;
    let stop = f.sample(&first, 1, 6_912_000, Stop);
    assert!(!f.report(&stop).await?.completion_applied);
    let movie = *f.media.as_uuid();
    let check = || async {
        let state = f.state().await?;
        assert_eq!(state.resume_policy.completion_threshold, 0.98);
        let pending = state.in_progress.get(&movie).expect("96% is pending");
        assert_eq!(pending.position, 6912.);
        assert_eq!(pending.ending_file_id, None);
        assert_eq!(f.cards().await?[0].position, 6912.);
        assert_eq!(f.home(&pool).await?, [(movie, true, 6912.)]);
        assert_eq!(f.global().await?.completion_count, 0);
        Ok::<_, anyhow::Error>(())
    };
    check().await?;
    let finish = f.command(&f.finish()).await?;
    f.undo(finish.action_id).await?;
    check().await?;

    // A client that supplied the file but received no reliable timing
    // decision must cross the same threshold at exactly 98%.
    let start = f.start();
    let (again, point) = f.select(&start, None, Some(6_912_000)).await?;
    assert_eq!(point, Some(6_912_000));
    assert_eq!(f.select(&start, None, Some(6_915_000)).await?.1, None);
    let before = f.sample(&again, 1, 7_055_999, Heartbeat);
    assert!(!f.report(&before).await?.completion_applied);
    let done = f.sample(&again, 2, 7_056_000, Stop);
    assert!(f.report(&done).await?.completion_applied);
    assert_eq!(f.global().await?.completion_count, 1);
    assert!(f.home(&pool).await?.is_empty());
    assert_eq!(f.select(&f.start(), None, Some(6_912_000)).await?.1, None);

    // A late unbound episode is still subject to the configured minimum
    // remaining time. Its saved point cannot acquire map privileges.
    let (e, _) = show(&pool).await?;
    let (first, _) = e.select(&e.start(), None, None).await?;
    e.report(&e.sample(&first, 1, 1_440_000, Stop)).await?;
    let (next, point) = e.select(&e.start(), None, Some(1_440_000)).await?;
    assert_eq!(point, Some(1_440_000));
    e.report(&e.sample(&next, 1, 1_441_000, Stop)).await?;
    assert_eq!(e.select(&e.start(), None, Some(1_441_000)).await?.1, None);
    assert_eq!(e.global().await?.completion_count, 0);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn unbound_legacy_and_incompatible_clocks_use_the_percentage(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::movie(&pool, 6_600_000).await?;
    let b = f
        .repo
        .begin_ordinary_viewing_authorized(&f.corpus, f.device, &f.start())
        .await?;
    assert!(
        !f.report(&f.sample(&b, 1, 6_600_000, Stop))
            .await?
            .completion_applied
    );
    assert_eq!(
        f.state().await?.in_progress[f.media.as_uuid()].ending_file_id,
        None
    );
    let new = f.begin().await?;
    let mut wrong_clock = f.sample(&new, 1, 6_600_000, Stop);
    wrong_clock.duration_ms = Some(7_500_000);
    assert!(!f.report(&wrong_clock).await?.completion_applied);
    assert_eq!(f.global().await?.completion_count, 0);
    assert_eq!(f.last().await?, None);
    let legacy = f
        .repo
        .begin_ordinary_viewing_authorized(&f.corpus, f.device, &f.start())
        .await?;
    assert!(
        f.report(&f.sample(&legacy, 1, 6_840_000, Heartbeat))
            .await?
            .completion_applied
    );
    assert_eq!(f.global().await?.completion_count, 1);

    let bound = f.begin().await?;
    f.report(&f.sample(&bound, 1, 6_000_000, Heartbeat)).await?;
    assert_eq!(f.last().await?, Some(6_000_000));
    let mut wrong_clock = f.sample(&bound, 2, 7_150_000, Stop);
    wrong_clock.duration_ms = Some(7_500_000);
    assert!(f.report(&wrong_clock).await?.completion_applied);
    assert_eq!(f.global().await?.completion_count, 2);
    // There is a completion row, but the newest decoder sample cannot be
    // safely offered as a destination on the selected cut.
    assert_eq!(f.last().await?, None);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn an_edit_cannot_rewrite_a_start_receipt_or_a_live_end_decision(
    pool: PgPool,
) -> Result<()> {
    let mut f = Fixture::movie(&pool, 7_185_000).await?;
    let start = f.start();
    let initial = f
        .repo
        .begin_ordinary_with_ending(&f.corpus, f.device, &start, &f.end)
        .await?;
    f.report(&f.sample(&initial, 1, 7_150_000, Heartbeat))
        .await?;

    // A reviewer changes the map. Neither the stamp nor the clock changed.
    sqlx::query("UPDATE playback_markers SET revision=gen_random_uuid() WHERE file_id=$1")
        .bind(f.end.file_id).execute(&pool).await?;
    f.end.finish_at_ms = 6_600_000;
    f.end.first_roll_ms = Some(6_500_000);
    f.repo
        .renew_ordinary_ending(&f.corpus, f.device, &initial)
        .await?;
    assert_eq!(f.last().await?, Some(7_150_000));
    let retry = f
        .repo
        .begin_ordinary_with_ending(&f.corpus, f.device, &start, &f.end)
        .await?;
    assert_eq!(initial, retry);

    let mut switch = f.start();
    switch.resume_viewing_id = Some(initial.viewing_id);
    let rotated = f
        .repo
        .begin_ordinary_with_ending(&f.corpus, f.device, &switch, &f.end)
        .await?;
    assert_eq!(rotated.viewing_id, initial.viewing_id);
    assert_ne!(rotated.delivery_id, initial.delivery_id);
    let stopped = f.report(&f.sample(&rotated, 1, 7_160_000, Stop)).await?;
    assert!(!stopped.completion_applied);
    assert_eq!(f.cards().await?[0].position, 7160.);
    assert_eq!(f.global().await?.completion_count, 0);

    // Only the following viewing takes the revised decision.
    let next = f.begin().await?;
    assert_ne!(next.viewing_id, initial.viewing_id);
    assert!(
        f.report(&f.sample(&next, 1, 7_160_000, Stop))
            .await?
            .completion_applied
    );
    assert_eq!(f.global().await?.completion_count, 1);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn only_an_unambiguous_release_can_own_a_cut_bound_viewing(
    pool: PgPool,
) -> Result<()> {
    let mut f = Fixture::movie(&pool, 7_185_000).await?;
    let primary = f.end;
    f.end.file_id = Uuid::now_v7();
    f.end.revision = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
         VALUES($1,$2,$3,'movie','/fixture/alternate.mkv','alternate.mkv',125)",
    ).bind(f.end.file_id).bind(MOVIES).bind(f.media.as_uuid()).execute(&pool).await?;
    sqlx::query(
        "INSERT INTO playback_markers(file_id,revision,source_stamp,media_id,duration_ms)
         VALUES($1,$2,'alternate',$3,$4)",
    ).bind(f.end.file_id).bind(f.end.revision).bind(f.media.as_uuid())
        .bind(f.end.duration_ms as i64).execute(&pool).await?;
    let start = f.start();
    let selected = f
        .repo
        .begin_ordinary_with_ending(&f.corpus, f.device, &start, &f.end)
        .await?;
    assert!(
        f.repo
            .begin_ordinary_with_ending(&f.corpus, f.device, &start, &primary,)
            .await
            .is_err()
    );
    f.report(&f.sample(&selected, 1, 7_150_000, Stop)).await?;
    assert_eq!(f.last().await?, Some(7_150_000));
    assert_eq!(
        f.state().await?.in_progress[f.media.as_uuid()].ending_file_id,
        Some(f.end.file_id)
    );
    assert!(
        f.repo
            .last_ordinary_position(
                &f.corpus,
                f.media,
                primary.file_id,
                primary.revision,
            )
            .await?
            .is_none()
    );

    let (episode, items) = show(&pool).await?;
    let bound = episode.begin().await?;
    episode
        .report(&episode.sample(&bound, 1, 1_470_000, Heartbeat))
        .await?;
    sqlx::query(
        "INSERT INTO episode_file_memberships(file_id,episode_id,position) VALUES ($1,$2,1)",
    ).bind(episode.end.file_id).bind(items[1]).execute(&pool).await?;
    assert!(episode.begin().await.is_err());
    assert!(
        episode
            .report(&episode.sample(&bound, 2, 1_490_000, Stop))
            .await
            .is_err()
    );
    assert!(episode.last().await?.is_none());
    assert_eq!(episode.global().await?.completion_count, 0);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn pending_bookmarks_survive_outages_but_cannot_move_to_a_new_clock(
    pool: PgPool,
) -> Result<()> {
    let movie = Fixture::movie(&pool, 7_185_000).await?;
    let (episode, _) = show(&pool).await?;
    for mut f in [movie, episode] {
        let owner = f.owner;
        let media = *f.media.as_uuid();
        let file = f.end.file_id;
        let source = f.end.revision;
        let position = f.end.finish_at_ms - 10_000;
        let binding = f.begin().await?;
        f.report(&f.sample(&binding, 1, position, Stop)).await?;
        let expected = [(media, true, position as f32 / 1000.)];
        assert_eq!(f.last().await?, Some(position));
        assert_eq!(f.home(&pool).await?, expected);
        let before: i64 = sqlx::query_scalar(
            "SELECT sequence FROM catalog_index_watch_sequence WHERE account_id=$1",
        ).bind(owner).fetch_one(&pool).await?;

        sqlx::query("UPDATE playback_markers SET stale=true WHERE file_id=$1")
            .bind(file)
            .execute(&pool)
            .await?;
        assert!(f.last().await?.is_none());
        assert!(!f.state().await?.in_progress.contains_key(&media));
        assert!(f.cards().await?.is_empty());
        assert!(f.home(&pool).await?.is_empty());
        let after: i64 = sqlx::query_scalar(
            "SELECT sequence FROM catalog_index_watch_sequence WHERE account_id=$1",
        ).bind(owner).fetch_one(&pool).await?;
        assert!(after > before);

        // The same presentation comes back with a different map revision.
        sqlx::query("UPDATE playback_markers SET stale=false,revision=gen_random_uuid() WHERE file_id=$1")
            .bind(file).execute(&pool).await?;
        assert_eq!(f.last().await?, Some(position));
        assert_eq!(f.home(&pool).await?, expected);
        assert_eq!(f.cards().await?[0].position, expected[0].2);
        assert_eq!(
            f.state().await?.in_progress[&media].ending_file_id,
            Some(file)
        );

        // Manual Finish can be undone after the editor's source is gone.
        // Restore the original binding, never the current file clock.
        let marked = f.command(&f.finish()).await?;
        assert_eq!(f.last().await?, Some(position));
        let replacement: Uuid = sqlx::query_scalar(
            "UPDATE playback_markers SET source_stamp='replacement' WHERE file_id=$1 RETURNING source_revision",
        ).bind(file).fetch_one(&pool).await?;
        assert_ne!(replacement, source);
        assert_eq!(f.undo(marked.action_id).await?.count_delta, -1);
        assert_eq!(f.global().await?.completion_count, 0);
        let restored: Uuid = sqlx::query_scalar(
            "SELECT ending_source_revision FROM user_watch_progress WHERE user_id=$1 AND media_uuid=$2",
        ).bind(owner).bind(media).fetch_one(&pool).await?;
        assert_eq!(restored, source);
        assert!(f.last().await?.is_none());
        assert!(!f.state().await?.in_progress.contains_key(&media));
        assert!(f.home(&pool).await?.is_empty());
        assert!(f.cards().await?.is_empty());

        f.end.revision = replacement;
        assert!(f.last().await?.is_none());
        let fresh = f.begin().await?;
        f.report(&f.sample(&fresh, 1, 300_000, Stop)).await?;
        assert_eq!(f.last().await?, Some(300_000));
        assert_eq!(f.home(&pool).await?, [(media, true, 300.)]);
    }
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn mapped_begin_and_undo_fence_unkeyed_writers(
    pool: PgPool,
) -> Result<()> {
    async fn unkeyed(f: &Fixture, position: f32) -> Result<()> {
        let duration = f.end.duration_ms as f32 / 1000.;
        let media_id = *f.media.as_uuid();
        if matches!(f.media, MediaID::Episode(_)) {
            f.repo
                .upsert_episode_identity_progress(
                    f.owner,
                    &EpisodeKey {
                        tmdb_series_id: SHOW as u64,
                        season_number: 1,
                        episode_number: 1,
                    },
                    position,
                    duration,
                    Some(media_id),
                )
                .await?;
        } else {
            f.repo
                .update_watch_progress(
                    f.owner,
                    &UpdateProgressRequest {
                        media_id,
                        media_type: VideoMediaType::Movie,
                        position,
                        duration,
                        episode: None,
                        last_media_uuid: None,
                    },
                )
                .await?;
        }
        Ok(())
    }

    let movie = Fixture::movie(&pool, 7_185_000).await?;
    let (episode, _) = show(&pool).await?;
    for f in [movie, episode] {
        let media = *f.media.as_uuid();
        let binding = f.begin().await?;
        // No mutation exists yet. An old unkeyed report cannot write a
        // bookmark or invalidate the first genuine sample.
        unkeyed(&f, 120.).await?;
        assert!(f.cards().await?.is_empty());
        let late = f.end.finish_at_ms - 10_000;
        let position = late as f32 / 1000.;
        let stop = f.report(&f.sample(&binding, 1, late, Stop)).await?;
        assert!(!stop.completion_applied);
        assert_eq!(f.cards().await?[0].position, position);

        let marked = f.command(&f.finish()).await?;
        assert_eq!(f.undo(marked.action_id).await?.count_delta, -1);
        // This timestamp is above the legacy threshold. An identical
        // report cannot turn an explicitly restored bookmark into a watch.
        unkeyed(&f, position).await?;
        assert_eq!(f.global().await?.completion_count, 0);
        assert_eq!(
            f.state().await?.in_progress[&media].ending_file_id,
            Some(f.end.file_id)
        );
        assert_eq!(f.home(&pool).await?, [(media, true, position)]);

        // No viewing is live. An unrelated position from a legacy player
        // still works, so Undo does not lock the title forever.
        unkeyed(&f, 300.).await?;
        assert_eq!(f.cards().await?[0].position, 300.);
    }
    Ok(())
}
