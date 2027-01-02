//! Real files under disposable library roots, with a separate PostgreSQL
//! database per test. Decoder evidence enters through the same stage and
//! publication interfaces used during a scan.
use anyhow::{Context, Result};
use ferrex_core::{
    api::types::playback::markers::{
        EditMarkers, Evidence, MarkerChange, MarkerFailure, MarkerJobState,
        MarkerKind, MarkerMaintenance, MarkerMap, MarkerPolicy, MarkerReview,
        MarkerScope, MarkerStage, MarkerStatus, MarkerWorker, ScanMarkers,
        Segment, SegmentKind, Suggestion,
    },
    database::{
        repositories::{
            content_access::PostgresContentAccessRepository,
            playback_markers::{
                MarkerActivity, MarkerAnalysis, MarkerFeatures, MarkerJob,
                MarkerResult, MarkerWork, PlaybackMarkers, source_stamp,
            },
        },
        repository_ports::content_access::ContentAccessRepository,
    },
    domain::{content_access::AuthorizedCorpus, watch::WatchResumePolicy},
    error::MediaError,
};
use ferrex_model::{
    MediaID,
    playback::cues::{CUE_GUARD_MS, CueKind, PlaybackCues},
};
use ferrex_transcode::inspect::Chapter;
use sqlx::PgPool;
use std::{fs, path::PathBuf, time::Duration};
use tempfile::TempDir;
use uuid::Uuid;

const MOVIES: Uuid = Uuid::from_u128(0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa);
const SHOWS: Uuid = Uuid::from_u128(0xcccccccccccccccccccccccccccccccc);
const DURATION: u64 = 1_800_000;

fn chapter(start_ms: u64, end_ms: u64, title: &str) -> Chapter {
    Chapter {
        start_ms,
        end_ms,
        title: title.into(),
    }
}

fn film_chapters() -> Vec<Chapter> {
    vec![
        chapter(0, 1_600_000, "Private chapter text"),
        chapter(1_600_000, 1_680_000, "Credits"),
        chapter(1_680_000, 1_710_000, "Mid-Credits Scene"),
        chapter(1_710_000, 1_760_000, "End Titles"),
        chapter(1_760_000, 1_790_000, "Post-Credits Scene"),
        chapter(1_790_000, DURATION, "Closing credits"),
    ]
}

fn reviewed() -> MarkerMap {
    MarkerMap {
        segments: vec![Segment {
            kind: SegmentKind::Credits,
            start_ms: 1_590_000,
            end_ms: DURATION,
        }],
        finish_at_ms: Some(1_600_000),
    }
}

struct Fixture {
    pool: PgPool,
    repo: PlaybackMarkers,
    corpus: AuthorizedCorpus,
    library: Uuid,
    media: MediaID,
    file: Uuid,
    root: TempDir,
}

impl Fixture {
    async fn new(
        pool: &PgPool,
        library: Uuid,
        staged: Option<&[Chapter]>,
    ) -> Result<Self> {
        let repo = PlaybackMarkers::new(pool.clone());
        let owner = Uuid::now_v7();
        let media = Uuid::now_v7();
        let file = Uuid::now_v7();
        let root = tempfile::tempdir()?;
        let path = root.path().join("Story.mkv");
        fs::write(&path, b"first cut")?;
        sqlx::query("UPDATE libraries SET paths=ARRAY[$2::text] WHERE id=$1")
            .bind(library)
            .bind(root.path().to_str())
            .execute(pool)
            .await?;
        sqlx::query(
            "INSERT INTO users(id,username,display_name) VALUES ($1,$2,$2)",
        )
        .bind(owner)
        .bind(owner.to_string())
        .execute(pool)
        .await?;

        // Header extraction can happen before the catalog writes either id.
        let metadata = path.metadata()?;
        if let Some(chapters) = staged {
            repo.stage(
                library,
                &source_stamp(&path, &metadata),
                DURATION,
                chapters,
            )
            .await?;
        }
        sqlx::query(
            "INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,technical_metadata)
             VALUES($1,$2,$3,$4::text::media_type,$5,'Story.mkv',$6,'{\"duration\":1800}')",
        )
        .bind(file)
        .bind(library)
        .bind(media)
        .bind(if library == MOVIES { "movie" } else { "episode" })
        .bind(path.to_str())
        .bind(metadata.len() as i64)
        .execute(pool)
        .await?;
        let media = if library == MOVIES {
            sqlx::query(
                "INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id)
                 VALUES($1,$2,$3,2100,'Story',1)",
            )
            .bind(media)
            .bind(library)
            .bind(file)
            .execute(pool)
            .await?;
            MediaID::Movie(media.into())
        } else {
            let series = Uuid::now_v7();
            let season = Uuid::now_v7();
            sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES ($1,$2,2100,'Series')")
                .bind(series)
                .bind(library)
                .execute(pool)
                .await?;
            sqlx::query(
                "INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id)
                 VALUES($1,$2,1,2100,$3)",
            )
            .bind(season)
            .bind(series)
            .bind(library)
            .execute(pool)
            .await?;
            sqlx::query(
                "INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id)
                 VALUES($1,$2,$3,$4,1,1,2100)",
            )
            .bind(media)
            .bind(series)
            .bind(season)
            .bind(file)
            .execute(pool)
            .await?;
            MediaID::Episode(media.into())
        };
        let corpus = PostgresContentAccessRepository::new(pool.clone())
            .resolve_corpus(owner)
            .await?;
        Ok(Self {
            pool: pool.clone(),
            repo,
            corpus,
            library,
            media,
            file,
            root,
        })
    }

    fn owner(&self) -> Uuid {
        self.corpus.account_id()
    }

    fn path(&self) -> PathBuf {
        self.root.path().join("Story.mkv")
    }

    fn stamp(&self) -> Result<String> {
        let path = self.path();
        Ok(source_stamp(&path, &path.metadata()?))
    }

    fn result(&self, chapters: Vec<Chapter>) -> Result<MarkerResult> {
        Ok(MarkerResult {
            stamp: self.stamp()?,
            duration_ms: DURATION,
            chapters: Some(chapters),
            sidecar: None,
            analysis: None,
        })
    }

    async fn scan(&self, mode: ScanMarkers) -> Result<()> {
        self.repo
            .maintain(
                self.owner(),
                self.library,
                MarkerMaintenance::Scan {
                    file_id: Some(self.file),
                    mode,
                },
            )
            .await?;
        Ok(())
    }

    async fn configure(&self, policy: MarkerPolicy) -> Result<()> {
        self.repo
            .maintain(
                self.owner(),
                self.library,
                MarkerMaintenance::Settings { policy },
            )
            .await?;
        Ok(())
    }

    async fn status(&self, job: Option<&MarkerJob>) -> Result<MarkerStatus> {
        let activity = job.map(|j| MarkerActivity {
            file: j.file,
            library: j.library,
            token: j.token(),
            stage: MarkerStage::Chapters,
            elapsed_secs: 11,
        });
        Ok(self
            .repo
            .status(
                self.owner(),
                self.library,
                &[self.file],
                MarkerWorker::Ready,
                activity,
            )
            .await?)
    }

    async fn claim(&self) -> Result<MarkerJob> {
        let job = self.repo.claim().await?.context("one due marker job")?;
        assert_eq!(job.file, self.file);
        Ok(job)
    }

    async fn import(&self) -> Result<MarkerReview> {
        // Avoid a real wait for the five-second import debounce.
        let rows = sqlx::query(
            "UPDATE playback_marker_jobs SET available_at=now() WHERE file_id=$1 AND kind='import'",
        ).bind(self.file).execute(&self.pool).await?.rows_affected();
        assert_eq!(rows, 1);
        let job = self.claim().await?;
        let source = self
            .repo
            .observation(&job, &self.stamp()?)
            .await?
            .context("staged header")?;
        assert_eq!(source.duration_ms, DURATION);
        assert!(
            self.repo
                .publish(&job, self.result(source.chapters)?)
                .await?
        );
        self.review().await
    }

    async fn review(&self) -> Result<MarkerReview> {
        Ok(self.repo.review(self.owner(), self.file, None).await?)
    }

    async fn edit(
        &self,
        revision: Uuid,
        change: MarkerChange,
    ) -> ferrex_core::error::Result<MarkerReview> {
        self.repo
            .review(
                self.owner(),
                self.file,
                Some(EditMarkers { revision, change }),
            )
            .await
    }

    async fn cues(&self, scenes: bool) -> Result<Option<PlaybackCues>> {
        Ok(self
            .repo
            .cues(&self.corpus, self.file, None, None, scenes)
            .await?)
    }
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn a_staged_film_exposes_two_guarded_scenes_only_on_its_own_delivery(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool, MOVIES, Some(&film_chapters())).await?;
    assert!(f.cues(true).await?.is_none());
    let review = f.import().await?;
    let page = f
        .repo
        .library(f.owner(), MOVIES, Some("sToRy"), None)
        .await?;
    assert_eq!(
        (page.total, page.with_chapters, page.recognized, page.queued),
        (1, 1, 1, 0)
    );
    assert_eq!(page.files.len(), 1);
    assert_eq!(page.files[0].revision, Some(review.revision));
    assert_eq!((page.files[0].chapters, page.files[0].recognized), (6, 5));
    assert!(
        f.repo
            .library(f.owner(), MOVIES, None, Some(f.file))
            .await?
            .files
            .is_empty()
    );
    assert!(
        f.repo
            .library(f.owner(), MOVIES, Some("%"), None)
            .await?
            .files
            .is_empty()
    );
    let plain = f.cues(false).await?.context("public cues")?;
    assert!(plain.scenes.is_empty());
    assert_eq!(plain.offers.len(), 2);
    assert_eq!(plain.first_credits_ms, Some(1_600_000));
    assert_eq!(plain.finish_at_ms, Some(1_790_000));
    let end = f
        .repo
        .ending(&f.corpus, f.media, f.file)
        .await?
        .context("ending")?;
    assert_eq!(end.revision, review.revision);
    assert_eq!(end.finish_at_ms, 1_790_000);
    assert_eq!(end.first_roll_ms, plain.first_credits_ms);
    assert!(
        f.repo
            .ending(&f.corpus, MediaID::Movie(Uuid::now_v7().into()), f.file)
            .await?
            .is_none()
    );

    let session = Uuid::now_v7();
    let device = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO auth_device_sessions(id,user_id,device_fingerprint,device_name,status,first_authenticated_by,trusted_until)
         VALUES($1,$2,$3,'Playback','trusted',$2,now()+interval '1 day')",
    ).bind(device).bind(f.owner()).bind(device.simple().to_string().repeat(2)).execute(&pool).await?;
    sqlx::query(
        "INSERT INTO playbacks(id,user_id,device_session_id,media_file_id,request,plan,marker_source_revision)
         VALUES($1,$2,$3,$4,'{}','{}',$5)",
    ).bind(session).bind(f.owner()).bind(device).bind(f.file).bind(end.revision).execute(&pool).await?;
    let bound = f
        .repo
        .cues(&f.corpus, f.file, Some(session), Some(device), true)
        .await?
        .context("bound cues")?;
    assert!(bound.valid_for(f.file, Some(session)));
    assert_eq!(bound.scenes.len(), 2);
    assert_eq!(bound.offers, plain.offers);
    for (offer, scene) in bound.offers.iter().zip(&bound.scenes) {
        assert_eq!(offer.kind, CueKind::Credits);
        assert!(offer.scene && !offer.automatic);
        assert_eq!(offer.to_ms, scene.target_ms);
        assert_eq!(scene.target_ms + CUE_GUARD_MS, scene.onset_ms);
    }
    for (session_id, device_id) in [
        (session, None),
        (session, Some(Uuid::now_v7())),
        (Uuid::now_v7(), Some(device)),
    ] {
        assert!(
            f.repo
                .cues(&f.corpus, f.file, Some(session_id), device_id, true)
                .await?
                .is_none()
        );
    }
    sqlx::query(
        "UPDATE playbacks SET used_at=now()-interval '2 days' WHERE id=$1",
    )
    .bind(session)
    .execute(&pool)
    .await?;
    assert!(
        f.repo
            .cues(&f.corpus, f.file, Some(session), Some(device), true)
            .await?
            .is_none()
    );
    // A metadata correction preserves the physical clock. A file with
    // the same size and duration can still be a different presentation.
    sqlx::query("UPDATE playbacks SET used_at=now() WHERE id=$1")
        .bind(session)
        .execute(&pool)
        .await?;
    f.edit(review.revision, MarkerChange::Save { map: reviewed() })
        .await?;
    assert!(
        f.repo
            .cues(&f.corpus, f.file, Some(session), Some(device), true)
            .await?
            .is_some()
    );
    let replacement = f.root.path().join("new.mkv");
    fs::write(&replacement, b"other cut")?;
    fs::rename(replacement, f.path())?;
    f.scan(ScanMarkers::Chapters).await?;
    let job = f.claim().await?;
    assert!(f.repo.publish(&job, f.result(film_chapters())?).await?);
    assert!(f.cues(true).await?.is_some());
    assert!(
        f.repo
            .cues(&f.corpus, f.file, Some(session), Some(device), true)
            .await?
            .is_none()
    );
    for payload in [
        serde_json::to_string(&review)?,
        serde_json::to_string(&page)?,
        serde_json::to_string(&bound)?,
    ] {
        assert!(!payload.to_lowercase().contains("private chapter text"));
        assert!(!payload.contains(&f.stamp()?));
        assert!(!payload.contains(f.root.path().to_str().unwrap()));
    }
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn episode_policy_separates_actions_from_ordinary_completion(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(
        &pool,
        SHOWS,
        Some(&[
            chapter(0, 35_000, "Recap"),
            chapter(35_000, 125_000, "ＯＰ"),
            chapter(1_665_000, 1_755_000, "ED"),
            chapter(1_755_000, DURATION, "Next episode preview"),
        ]),
    )
    .await?;
    let review = f.import().await?;
    assert_eq!(review.chapters.len(), 4);
    let cues = f.cues(true).await?.context("episode actions")?;
    assert_eq!(
        cues.offers.iter().map(|o| o.kind).collect::<Vec<_>>(),
        [CueKind::Recap, CueKind::Opening, CueKind::Ending]
    );
    assert!(cues.offers.iter().all(|o| !o.automatic && !o.scene));
    assert_eq!(cues.finish_at_ms, Some(1_665_000));
    assert!(f.repo.ending(&f.corpus, f.media, f.file).await?.is_some());

    f.configure(MarkerPolicy {
        completion: false,
        ..Default::default()
    })
    .await?;
    let navigation = f.cues(false).await?.context("navigation only")?;
    assert_eq!(navigation.offers, cues.offers);
    assert!(navigation.finish_at_ms.is_none());
    assert!(f.repo.ending(&f.corpus, f.media, f.file).await?.is_none());
    f.configure(MarkerPolicy {
        offers: false,
        ..Default::default()
    })
    .await?;
    let finish = f.cues(false).await?.context("completion only")?;
    assert!(finish.offers.is_empty());
    assert_eq!(finish.finish_at_ms, cues.finish_at_ms);
    f.configure(MarkerPolicy {
        offers: false,
        completion: false,
        ..Default::default()
    })
    .await?;
    assert!(f.cues(true).await?.is_none());
    assert!(f.repo.ending(&f.corpus, f.media, f.file).await?.is_none());
    assert_eq!(f.review().await?.revision, review.revision);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn review_preview_is_private_and_a_revision_guards_save_reset_and_undo(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool, MOVIES, Some(&film_chapters())).await?;
    let original = f.import().await?;
    let preview = f
        .edit(original.revision, MarkerChange::Preview { map: reviewed() })
        .await?;
    assert_eq!(preview.revision, original.revision);
    assert_eq!(preview.playback.finish_at_ms, reviewed().finish_at_ms);
    assert!(preview.saved.is_none() && !preview.can_undo);
    assert_eq!(f.review().await?, original);
    assert_eq!(f.cues(true).await?, Some(original.playback.clone()));

    let mut invalid = reviewed();
    invalid.finish_at_ms = Some(1_000_000);
    for change in [
        MarkerChange::Preview {
            map: invalid.clone(),
        },
        MarkerChange::Save { map: invalid },
        MarkerChange::ApproveTheme {
            start_ms: 10_000,
            end_ms: 95_000,
        },
    ] {
        assert!(matches!(
            f.edit(original.revision, change).await,
            Err(MediaError::InvalidMedia(_))
        ));
    }
    assert_eq!(f.review().await?, original);
    let saved = f
        .edit(original.revision, MarkerChange::Save { map: reviewed() })
        .await?;
    assert_ne!(saved.revision, original.revision);
    assert_eq!(saved.saved, Some(reviewed()));
    assert!(saved.can_undo);
    assert_eq!(saved.playback.finish_at_ms, preview.playback.finish_at_ms);
    assert_eq!(f.cues(true).await?, Some(saved.playback.clone()));
    let source = f
        .repo
        .ending(&f.corpus, f.media, f.file)
        .await?
        .context("reviewed ending")?;
    assert_eq!(source.revision, original.revision);
    assert_ne!(source.revision, saved.revision);
    assert_eq!(Some(source.finish_at_ms), saved.playback.finish_at_ms);
    assert!(matches!(
        f.edit(original.revision, MarkerChange::Reset).await,
        Err(MediaError::Conflict(_))
    ));
    assert_eq!(f.review().await?, saved);

    let reset = f.edit(saved.revision, MarkerChange::Reset).await?;
    assert_eq!(reset.playback.scenes, original.playback.scenes);
    assert!(reset.saved.is_none() && reset.can_undo);
    let restored = f.edit(reset.revision, MarkerChange::Undo).await?;
    assert_eq!(restored.saved, saved.saved);
    assert!(!restored.can_undo);
    assert!(matches!(
        f.edit(restored.revision, MarkerChange::Undo).await,
        Err(MediaError::Conflict(_))
    ));
    let muted = f
        .edit(
            restored.revision,
            MarkerChange::Save {
                map: MarkerMap::default(),
            },
        )
        .await?;
    assert_eq!(muted.saved, Some(MarkerMap::default()));
    assert!(f.cues(true).await?.is_none());
    assert!(f.repo.ending(&f.corpus, f.media, f.file).await?.is_none());
    assert_eq!(
        f.edit(muted.revision, MarkerChange::Undo).await?.saved,
        saved.saved
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn an_unobserved_replacement_hides_cues_and_an_old_worker_cannot_republish(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool, MOVIES, Some(&film_chapters())).await?;
    let first = f.import().await?;
    let saved = f
        .edit(first.revision, MarkerChange::Save { map: reviewed() })
        .await?;
    f.scan(ScanMarkers::Chapters).await?;
    let in_flight = f.claim().await?;
    let old = f.result(film_chapters())?;
    // Replace the file before the scanner has seen the new inode.
    let other = f.root.path().join("new.mkv");
    fs::write(&other, b"another cut")?;
    fs::rename(&other, f.path())?;
    assert_ne!(f.stamp()?, old.stamp);
    assert!(f.cues(true).await?.is_none());
    assert!(matches!(
        f.edit(saved.revision, MarkerChange::Reset).await,
        Err(MediaError::Conflict(_))
    ));

    sqlx::query("UPDATE media_files SET file_size=$2 WHERE id=$1")
        .bind(f.file)
        .bind(f.path().metadata()?.len() as i64)
        .execute(&pool)
        .await?;
    assert!(!f.repo.publish(&in_flight, old).await?);
    assert!(f.repo.review(f.owner(), f.file, None).await.is_err());
    // An already-enrolled file can also receive fresh observations from
    // the existing thorough inspector. Repeated observations coalesce.
    for _ in 0..2 {
        f.repo
            .stage_for_file(MOVIES, f.file, &f.stamp()?, DURATION, &[])
            .await?;
    }
    let second = f.import().await?;
    assert_ne!(saved.revision, second.revision);
    assert!(second.changed_cut && second.saved.is_none() && !second.can_undo);
    assert!(second.playback.first_credits_ms.is_none());
    assert!(f.cues(true).await?.is_none());
    assert!(matches!(
        f.edit(saved.revision, MarkerChange::Save { map: reviewed() })
            .await,
        Err(MediaError::Conflict(_))
    ));
    assert!(f.repo.claim().await?.is_none());
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn current_grants_and_the_viewer_snapshot_are_both_required(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool, MOVIES, Some(&film_chapters())).await?;
    let review = f.import().await?;
    assert!(f.cues(true).await?.is_some());
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1")
        .bind(f.owner()).execute(&pool).await?;
    assert!(f.cues(true).await?.is_none());
    assert!(f.repo.ending(&f.corpus, f.media, f.file).await?.is_none());
    assert!(matches!(
        f.repo.library(f.owner(), f.library, None, None).await,
        Err(MediaError::NotFound(_))
    ));
    assert!(matches!(
        f.repo.review(f.owner(), f.file, None).await,
        Err(MediaError::NotFound(_))
    ));
    assert!(matches!(
        f.edit(review.revision, MarkerChange::Reset).await,
        Err(MediaError::NotFound(_))
    ));
    assert!(matches!(
        f.repo
            .maintain(
                f.owner(),
                f.library,
                MarkerMaintenance::Scan {
                    file_id: None,
                    mode: ScanMarkers::Analyze,
                }
            )
            .await,
        Err(MediaError::NotFound(_))
    ));
    assert!(f.repo.claim().await?.is_none());

    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES ($1,$2)")
        .bind(f.owner()).bind(f.library).execute(&pool).await?;
    assert!(f.cues(true).await?.is_none());
    let current = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(f.owner())
        .await?;
    assert_eq!(
        f.repo.cues(&current, f.file, None, None, true).await?,
        Some(review.playback)
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn job_leases_skip_locks_and_cancel_or_retry_fences_a_late_publication(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool, MOVIES, None).await?;
    f.scan(ScanMarkers::Chapters).await?;
    let mut guard = pool.begin().await?;
    sqlx::query(
        "SELECT file_id FROM playback_marker_jobs WHERE file_id=$1 FOR UPDATE",
    )
    .bind(f.file)
    .fetch_one(&mut *guard)
    .await?;
    let unblocked =
        tokio::time::timeout(Duration::from_secs(2), f.repo.claim()).await?;
    assert!(unblocked?.is_none());
    guard.rollback().await?;

    f.configure(MarkerPolicy {
        paused: true,
        ..Default::default()
    })
    .await?;
    assert!(f.repo.claim().await?.is_none());
    f.configure(MarkerPolicy::default()).await?;
    let first = f.claim().await?;
    assert!(f.repo.claim().await?.is_none());
    assert!(f.repo.observation(&first, &f.stamp()?).await?.is_none());
    sqlx::query(
        "UPDATE playback_marker_jobs SET available_at=now() WHERE file_id=$1",
    )
    .bind(f.file)
    .execute(&pool)
    .await?;
    let retry = f.claim().await?;
    assert!(!f.repo.publish(&first, f.result(film_chapters())?).await?);
    f.scan(ScanMarkers::Cancel).await?;
    assert!(!f.repo.publish(&retry, f.result(film_chapters())?).await?);
    assert!(f.repo.claim().await?.is_none());
    assert!(f.cues(true).await?.is_none());

    f.scan(ScanMarkers::Chapters).await?;
    let current = f.claim().await?;
    let mut observed = f.result(film_chapters())?;
    observed.sidecar = Some(reviewed());
    assert!(f.repo.publish(&current, observed).await?);
    assert_eq!(f.review().await?.chapters, reviewed().segments);
    let cues = f.cues(true).await?.context("reviewed sidecar")?;
    assert_eq!(cues.finish_at_ms, reviewed().finish_at_ms);
    assert!(cues.scenes.is_empty());
    assert!(!f.repo.publish(&current, f.result(film_chapters())?).await?);
    assert_eq!(f.cues(true).await?, Some(cues));
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn a_sidecar_does_not_move_to_a_replacement_with_the_same_duration(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool, MOVIES, None).await?;
    for pass in 0..4 {
        if pass == 1 {
            let replacement = f.root.path().join("new.mkv");
            fs::write(&replacement, b"other cut")?;
            fs::rename(replacement, f.path())?;
        }
        f.scan(ScanMarkers::Chapters).await?;
        let job = f.claim().await?;
        let mut payload = f.result(film_chapters())?;
        let mut map = reviewed();
        if pass == 3 {
            map.segments[0].start_ms += 1_000;
            map.finish_at_ms = Some(1_601_000);
        }
        payload.sidecar = Some(map.clone());
        assert!(f.repo.publish(&job, payload).await?);
        let review = f.review().await?;
        if matches!(pass, 1 | 2) {
            assert!(review.changed_cut && review.chapters.is_empty());
            assert!(f.cues(true).await?.is_none());
        } else {
            assert!(!review.changed_cut);
            assert_eq!(review.chapters, map.segments);
            assert_eq!(
                f.cues(true).await?.unwrap().finish_at_ms,
                map.finish_at_ms
            );
        }
    }
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn unknown_chapters_offer_no_map_and_a_stinger_keyword_has_no_location(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(
        &pool,
        MOVIES,
        Some(&[
            chapter(0, 1_600_000, "1"),
            chapter(1_600_000, DURATION, "Credits where due"),
        ]),
    )
    .await?;
    let review = f.import().await?;
    assert!(review.chapters.is_empty());
    assert!(f.cues(true).await?.is_none());
    assert!(f.repo.ending(&f.corpus, f.media, f.file).await?.is_none());
    assert!(
        f.repo
            .cues(&f.corpus, Uuid::now_v7(), None, None, true)
            .await?
            .is_none()
    );

    sqlx::query(
        "INSERT INTO movie_keywords(movie_id,library_id,batch_id,keyword_id,name)
         VALUES($1,$2,1,17,'after-credits stinger')",
    ).bind(f.media.as_uuid()).bind(MOVIES).execute(&pool).await?;
    let warning = f.cues(true).await?.context("keyword warning")?;
    assert!(
        warning.scene_hint
            && warning.scenes.is_empty()
            && warning.offers.is_empty()
    );
    assert!(
        warning.finish_at_ms.is_none() && warning.first_credits_ms.is_none()
    );
    let fallback = f
        .repo
        .ending(&f.corpus, f.media, f.file)
        .await?
        .context("ordinary percentage")?;
    let threshold = WatchResumePolicy::from_env().completion_threshold;
    assert_eq!(
        fallback.finish_at_ms,
        (DURATION as f64 * f64::from(threshold)).round() as u64
    );
    assert!(fallback.first_roll_ms.is_none());
    Ok(())
}

async fn assert_cache_size(f: &Fixture, expected: u64) -> Result<()> {
    let counter: i64 = sqlx::query_scalar(
        "SELECT bytes FROM playback_marker_storage WHERE library_id=$1",
    )
    .bind(f.library)
    .fetch_one(&f.pool)
    .await?;
    let library = f.repo.library(f.owner(), f.library, None, None).await?;
    assert_eq!(counter, expected as i64);
    assert_eq!(library.cache_bytes, expected);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn a_reviewed_theme_requires_a_separate_placement_and_live_permission(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool, SHOWS, None).await?;
    // A second analysis replaces both byte counts, without double billing.
    for size in [24usize, 17] {
        f.scan(ScanMarkers::Analyze).await?;
        let job = f.claim().await?;
        assert_eq!(job.work, MarkerWork::Analyze);
        assert!(f.repo.comparison(&job).await?.peers.is_empty());
        let mut result = f.result(vec![])?;
        result.analysis = Some(MarkerAnalysis {
            features: MarkerFeatures {
                opening: Some(vec![7; size]),
                ending: Some(vec![8; 6]),
            },
            ..Default::default()
        });
        assert!(f.repo.publish(&job, result).await?);
        assert_cache_size(&f, size as u64 + 6).await?;
    }
    let original = Segment {
        kind: SegmentKind::Opening,
        start_ms: 41_000,
        end_ms: 131_000,
    };
    let saved = f
        .edit(
            f.review().await?.revision,
            MarkerChange::Save {
                map: MarkerMap {
                    segments: vec![original],
                    finish_at_ms: None,
                },
            },
        )
        .await?;
    assert!(!saved.playback.offers[0].automatic);

    let second = Uuid::now_v7();
    let media = Uuid::now_v7();
    let path = f.root.path().join("Second.mkv");
    fs::write(&path, b"episode two")?;
    let metadata = path.metadata()?;
    let stamp = source_stamp(&path, &metadata);
    sqlx::query(
        "INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
         VALUES($1,$2,$3,'episode',$4,'Second.mkv',$5)",
    ).bind(second).bind(SHOWS).bind(media).bind(path.to_str())
        .bind(metadata.len() as i64).execute(&pool).await?;
    sqlx::query(
        "INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id)
         SELECT $1,series_id,season_id,$2,season_number,2,tmdb_series_id
         FROM episode_references WHERE id=$3",
    ).bind(media).bind(second).bind(f.media.as_uuid()).execute(&pool).await?;
    f.repo
        .maintain(
            f.owner(),
            SHOWS,
            MarkerMaintenance::Scan {
                file_id: Some(second),
                mode: ScanMarkers::Analyze,
            },
        )
        .await?;
    let analyze = f.repo.claim().await?.context("second episode analysis")?;
    assert_eq!((analyze.file, analyze.work), (second, MarkerWork::Analyze));
    let comparison = f.repo.comparison(&analyze).await?;
    assert_eq!(comparison.peers.len(), 1);
    assert_eq!(comparison.peers[0].opening, Some(vec![7; 17]));
    assert_eq!(comparison.peers[0].ending, Some(vec![8; 6]));
    assert!(comparison.examples.is_empty());
    let second_result = |analysis| MarkerResult {
        stamp: stamp.clone(),
        duration_ms: DURATION,
        chapters: Some(vec![]),
        sidecar: None,
        analysis: Some(analysis),
    };
    let analyzed = second_result(MarkerAnalysis {
        features: MarkerFeatures {
            opening: Some(vec![9; 11]),
            ending: None,
        },
        ..Default::default()
    });
    assert!(f.repo.publish(&analyze, analyzed).await?);
    assert_cache_size(&f, 34).await?;
    assert!(f.repo.claim().await?.is_none());
    assert!(
        f.repo
            .cues(&f.corpus, second, None, None, false)
            .await?
            .is_none()
    );

    let approved = f
        .edit(
            saved.revision,
            MarkerChange::ApproveTheme {
                start_ms: original.start_ms,
                end_ms: original.end_ms,
            },
        )
        .await?;
    let rematch = f.repo.claim().await?.context("rematch after approval")?;
    assert_eq!((rematch.file, rematch.work), (second, MarkerWork::Match));
    let features = f
        .repo
        .cached(&rematch, &stamp)
        .await?
        .context("second signature")?;
    assert_eq!(features.opening, Some(vec![9; 11]));
    assert!(f.repo.cached(&rematch, &f.stamp()?).await?.is_none());
    let comparison = f.repo.comparison(&rematch).await?;
    assert_eq!(comparison.examples.len(), 1);
    let example = &comparison.examples[0];
    assert_eq!(example.range, original.start_ms..original.end_ms);
    assert_eq!(example.bytes, vec![7; 17]);

    // The second episode has a different cold open. The match supplies its
    // own safe interior. Approval alone never copies absolute timecodes.
    let candidate = Suggestion {
        segment: Segment {
            kind: SegmentKind::Opening,
            start_ms: 83_000,
            end_ms: 173_000,
        },
        evidence: Evidence::Template,
        safe: Some([84_200, 171_800]),
        theme_id: Some(example.id),
        video: 4,
        audio: Some(1),
    };
    let matched = second_result(MarkerAnalysis {
        suggestions: vec![candidate.clone()],
        ..Default::default()
    });
    assert!(f.repo.publish(&rematch, matched).await?);
    assert_cache_size(&f, 34).await?;
    assert!(f.repo.claim().await?.is_none());
    assert!(
        f.repo
            .cues(&f.corpus, second, None, None, false)
            .await?
            .is_none()
    );

    f.configure(MarkerPolicy {
        use_templates: true,
        ..Default::default()
    })
    .await?;
    let original = f.cues(true).await?.context("reviewed example")?;
    assert_eq!(original.offers[0].theme_id, Some(example.id));
    assert!(!original.offers[0].automatic);
    let cues = f
        .repo
        .cues(&f.corpus, second, None, None, false)
        .await?
        .context("approved match")?;
    assert_eq!(cues.offers.len(), 1);
    let offer = &cues.offers[0];
    assert!(offer.automatic && offer.kind == CueKind::Opening);
    assert_eq!(offer.theme_id, Some(example.id));
    assert_eq!((offer.from_ms, offer.to_ms), (84_200, 171_800));
    // Suspend permission on all targets during a pending inspection or
    // season correction, even when the library queue is paused. If the same
    // approved observation returns unchanged, no rematch is needed.
    for (invalid, restored) in [
        (
            "UPDATE playback_markers SET stale=true WHERE file_id=$1",
            "UPDATE playback_markers SET stale=false WHERE file_id=$1",
        ),
        (
            "UPDATE episode_references SET season_number=season_number+1 WHERE file_id=$1",
            "UPDATE episode_references SET season_number=season_number-1 WHERE file_id=$1",
        ),
    ] {
        sqlx::query(invalid).bind(f.file).execute(&pool).await?;
        assert!(f.repo.comparison(&rematch).await?.examples.is_empty());
        assert!(
            f.repo
                .cues(&f.corpus, second, None, None, false)
                .await?
                .is_none()
        );
        sqlx::query(restored).bind(f.file).execute(&pool).await?;
        assert_eq!(f.repo.comparison(&rematch).await?.examples.len(), 1);
        assert_eq!(
            f.repo
                .cues(&f.corpus, second, None, None, false)
                .await?
                .as_ref(),
            Some(&cues)
        );
    }
    // A reported loss on the generated placement suspends only the
    // affected cut. The approved example and watch state do not change.
    let session = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO playbacks(id,user_id,media_file_id,request,plan,marker_source_revision)
         SELECT $1,$2,file_id,'{}','{}',source_revision FROM playback_markers WHERE file_id=$3",
    ).bind(session).bind(f.owner()).bind(second).execute(&pool).await?;
    let report = ferrex_model::playback::cues::CueReport {
        session,
        revision: cues.revision,
        offer_id: offer.id,
        issue: ferrex_model::playback::cues::TimingIssue::MissedScene,
    };
    assert!(
        !f.repo
            .report(&f.corpus, second, Some(Uuid::new_v4()), report)
            .await?
    );
    // A converter has its own presentation clock. Even an otherwise correct
    // session cannot receive the Original's offers or flag their timing.
    sqlx::query("UPDATE playbacks SET stream='{}'::jsonb WHERE id=$1")
        .bind(session)
        .execute(&pool)
        .await?;
    assert!(
        f.repo
            .cues(&f.corpus, second, Some(session), None, false)
            .await?
            .is_none()
    );
    assert!(!f.repo.report(&f.corpus, second, None, report).await?);
    assert_eq!(
        f.repo
            .cues(&f.corpus, second, None, None, false)
            .await?
            .as_ref(),
        Some(&cues)
    );
    sqlx::query("UPDATE playbacks SET stream=NULL WHERE id=$1")
        .bind(session)
        .execute(&pool)
        .await?;
    assert!(f.repo.report(&f.corpus, second, None, report).await?);
    assert!(!f.repo.report(&f.corpus, second, None, report).await?);
    let flagged = f.repo.review(f.owner(), second, None).await?;
    assert_eq!(flagged.reports.len(), 1);
    assert!(flagged.reports[0].generated);
    assert!(flagged.playback.offers.is_empty());
    assert!(
        f.repo
            .cues(&f.corpus, second, None, None, false)
            .await?
            .is_none()
    );
    assert_eq!(f.cues(true).await?, Some(original));
    let page = f.repo.library(f.owner(), SHOWS, None, None).await?;
    assert_eq!(page.reported, 1);
    assert!(page.files[0].reported && page.files[0].file_id == second);
    let next = f.repo.library(f.owner(), SHOWS, None, Some(second)).await?;
    assert_eq!(next.files.len(), 1);
    assert_eq!(next.files[0].file_id, f.file);
    let dismiss = |revision| {
        Some(EditMarkers {
            revision,
            change: MarkerChange::DismissReports,
        })
    };
    assert!(matches!(
        f.repo
            .review(f.owner(), second, dismiss(cues.revision))
            .await,
        Err(MediaError::Conflict(_))
    ));
    let checked = f
        .repo
        .review(f.owner(), second, dismiss(flagged.revision))
        .await?;
    assert!(checked.reports.is_empty() && checked.saved.is_none());
    assert_eq!(checked.playback.offers, cues.offers);
    let restored = f
        .repo
        .cues(&f.corpus, second, None, None, false)
        .await?
        .unwrap();
    assert_eq!(restored.offers, cues.offers);
    assert_eq!(restored.revision, checked.revision);
    f.edit(approved.revision, MarkerChange::Reset).await?;
    assert!(
        f.repo
            .cues(&f.corpus, second, None, None, false)
            .await?
            .is_none()
    );
    assert!(f.repo.comparison(&rematch).await?.examples.is_empty());
    assert_cache_size(&f, 34).await?;

    f.configure(MarkerPolicy {
        use_templates: true,
        cache_mib: 0,
        ..Default::default()
    })
    .await?;
    assert_cache_size(&f, 0).await?;
    assert!(f.repo.cached(&rematch, &stamp).await?.is_none());
    assert!(f.repo.comparison(&rematch).await?.peers.is_empty());
    let retained = f.repo.review(f.owner(), second, None).await?;
    assert_eq!(retained.suggestions, [candidate]);
    assert!(retained.playback.offers.is_empty());
    Ok(())
}

// A corrected timeline can keep exactly the same file observation. Neither the
// correction nor a second, identical scan can restore a decision from the old clock.
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn a_duration_correction_quarantines_the_previous_edit(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool, MOVIES, Some(&film_chapters())).await?;
    let first = f.import().await?;
    f.edit(first.revision, MarkerChange::Save { map: reviewed() })
        .await?;
    for _ in 0..2 {
        f.scan(ScanMarkers::Chapters).await?;
        let job = f.claim().await?;
        let mut corrected = f.result(Vec::new())?;
        corrected.duration_ms += 30_000;
        assert!(f.repo.publish(&job, corrected).await?);
        let next = f.review().await?;
        assert!(next.changed_cut && next.saved.is_none() && !next.can_undo);
        assert_eq!(next.playback.finish_at_ms, None);
        assert!(f.cues(true).await?.is_none());
    }
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn a_last_attempt_is_pending_until_failure_or_expiry(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool, MOVIES, None).await?;
    f.scan(ScanMarkers::Chapters).await?;
    sqlx::query("UPDATE playback_marker_jobs SET attempts=3 WHERE file_id=$1")
        .bind(f.file)
        .execute(&pool)
        .await?;
    let last = f.claim().await?;
    let stats = f.repo.library(f.owner(), MOVIES, None, None).await?;
    assert_eq!((stats.queued, stats.failed), (1, 0));
    assert!(stats.files[0].queued && !stats.files[0].failed);
    f.configure(MarkerPolicy {
        paused: true,
        ..Default::default()
    })
    .await?;
    assert!(!f.repo.keep(&last).await?);
    assert!(!f.repo.publish(&last, f.result(film_chapters())?).await?);
    f.repo.release(&last, false).await?;
    assert_eq!(
        sqlx::query_scalar::<_, i32>(
            "SELECT attempts::int FROM playback_marker_jobs WHERE file_id=$1"
        )
        .bind(f.file)
        .fetch_one(&pool)
        .await?,
        3
    );
    f.configure(MarkerPolicy::default()).await?;
    sqlx::query(
        "UPDATE playback_marker_jobs SET available_at=now() WHERE file_id=$1",
    )
    .bind(f.file)
    .execute(&pool)
    .await?;
    let last = f.claim().await?;
    f.repo.release(&last, true).await?;
    let stats = f.repo.library(f.owner(), MOVIES, None, None).await?;
    assert_eq!((stats.queued, stats.failed), (0, 1));
    assert!(!stats.files[0].queued && stats.files[0].failed);
    assert!(f.repo.claim().await?.is_none());
    // A worker can also disappear on its last attempt. The expired lease
    // is recoverable and its old token cannot publish a result.
    sqlx::query("UPDATE playback_marker_jobs SET failure=NULL,available_at=now() WHERE file_id=$1")
        .bind(f.file).execute(&pool).await?;
    let lost = f.status(Some(&last)).await?;
    assert_eq!((lost.leased, lost.failed), (0, 1));
    assert_eq!(lost.example_issue, Some(MarkerFailure::Interrupted));
    assert_eq!(lost.jobs[0].issue, Some(MarkerFailure::Interrupted));
    f.repo
        .maintain(f.owner(), MOVIES, MarkerMaintenance::RetryFailed)
        .await?;
    assert!(!f.repo.publish(&last, f.result(vec![])?).await?);
    assert_eq!(f.status(None).await?.waiting, 1);
    Ok(())
}

// A retry that only got through the opening is not evidence against an earlier
// interruption. It cannot open a new shortcut through previously protected frames.
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn a_partial_analysis_cannot_erase_a_tail_warning(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool, SHOWS, None).await?;
    let intrusion = Suggestion {
        segment: Segment {
            kind: SegmentKind::Protected,
            start_ms: 1_759_000,
            end_ms: 1_759_500,
        },
        evidence: Evidence::Uncertain,
        safe: None,
        theme_id: None,
        video: 0,
        audio: Some(1),
    };
    for (i, partial) in [false, true, false].into_iter().enumerate() {
        f.scan(ScanMarkers::Analyze).await?;
        let job = f.claim().await?;
        let mut data =
            f.result(vec![chapter(1_600_000, DURATION, "End credits")])?;
        data.analysis = Some(MarkerAnalysis {
            suggestions: if i == 0 {
                vec![intrusion.clone()]
            } else {
                vec![]
            },
            preserve_tail: partial,
            ..Default::default()
        });
        assert!(f.repo.publish(&job, data).await?);
        let review = f.review().await?;
        assert_eq!(review.suggestions.contains(&intrusion), i < 2);
        assert_eq!(review.playback.finish_at_ms, (i == 2).then_some(1_600_000));
        let state = f.repo.library(f.owner(), SHOWS, None, None).await?;
        assert_eq!(state.queued, u64::from(partial));
        let complete: bool = sqlx::query_scalar(
            "SELECT analyzed FROM playback_markers WHERE file_id=$1",
        )
        .bind(f.file)
        .fetch_one(&pool)
        .await?;
        assert_eq!(complete, !partial);
    }
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn claim_respects_library_pause_priority_and_locked_jobs(
    pool: PgPool,
) -> Result<()> {
    let film = Fixture::new(&pool, MOVIES, None).await?;
    let show = Fixture::new(&pool, SHOWS, None).await?;
    show.repo
        .maintain(
            show.owner(),
            SHOWS,
            MarkerMaintenance::Scan {
                file_id: None,
                mode: ScanMarkers::Chapters,
            },
        )
        .await?;
    // A single file takes precedence over an older library scan.
    film.scan(ScanMarkers::Chapters).await?;
    let first = film.claim().await?;
    assert!(film.repo.publish(&first, film.result(vec![])?).await?);
    film.scan(ScanMarkers::Chapters).await?;
    let paused = MarkerPolicy {
        paused: true,
        ..Default::default()
    };
    film.configure(paused.clone()).await?;
    show.configure(paused).await?;
    assert!(film.repo.claim().await?.is_none());

    // A lower priority scan can make progress while the other library is paused.
    show.configure(MarkerPolicy::default()).await?;
    let job = show.claim().await?;
    assert_eq!(job.library, SHOWS);
    assert!(show.repo.publish(&job, show.result(vec![])?).await?);
    show.scan(ScanMarkers::Chapters).await?;
    film.configure(MarkerPolicy::default()).await?;

    // Skip a locked film without blocking another library. Once the lock
    // clears the earlier request is still eligible and has all its retries.
    let mut tx = pool.begin().await?;
    sqlx::query(
        "SELECT 1 FROM playback_marker_jobs WHERE file_id=$1 FOR UPDATE",
    )
    .bind(film.file)
    .execute(&mut *tx)
    .await?;
    let other =
        tokio::time::timeout(Duration::from_secs(3), show.claim()).await??;
    assert_eq!(other.library, SHOWS);
    tx.rollback().await?;
    let due = film.claim().await?;
    assert_eq!(due.library, MOVIES);
    let tries: i16 = sqlx::query_scalar(
        "SELECT attempts FROM playback_marker_jobs WHERE file_id=$1",
    )
    .bind(film.file)
    .fetch_one(&pool)
    .await?;
    assert_eq!(tries, 1);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn a_failed_opening_can_retry_without_repeating_or_losing_the_tail(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool, SHOWS, None).await?;
    let opening = Suggestion {
        segment: Segment {
            kind: SegmentKind::Opening,
            start_ms: 20_000,
            end_ms: 100_000,
        },
        evidence: Evidence::Recurrence,
        safe: None,
        theme_id: None,
        video: 0,
        audio: Some(1),
    };
    let uncertain = Suggestion {
        segment: Segment {
            kind: SegmentKind::Protected,
            start_ms: 1_720_000,
            end_ms: 1_750_000,
        },
        evidence: Evidence::Uncertain,
        ..opening.clone()
    };
    let run = |suggestions, preserve_opening| -> Result<_> {
        let mut data =
            f.result(vec![chapter(1_600_000, DURATION, "End credits")])?;
        data.analysis = Some(MarkerAnalysis {
            preserve_opening,
            suggestions,
            ..Default::default()
        });
        Ok(data)
    };
    f.scan(ScanMarkers::Analyze).await?;
    let first = f.claim().await?;
    assert!(
        f.repo
            .publish(&first, run(vec![opening.clone()], false)?)
            .await?
    );
    f.scan(ScanMarkers::Analyze).await?;
    let failed = f.claim().await?;
    assert!(
        f.repo
            .publish(&failed, run(vec![uncertain.clone()], true)?)
            .await?
    );
    let review = f.review().await?;
    assert_eq!(review.suggestions, [opening, uncertain.clone()]);
    let partial = f.status(None).await?;
    assert_eq!(partial.example_issue, Some(MarkerFailure::Opening));
    assert_eq!((partial.retrying, partial.runs[0].completed), (1, 0));
    assert!(review.playback.finish_at_ms.is_none());
    sqlx::query(
        "UPDATE playback_marker_jobs SET available_at=now() WHERE file_id=$1",
    )
    .bind(f.file)
    .execute(&pool)
    .await?;
    let retry = f.claim().await?;
    assert!(retry.opening_only(&f.stamp()?));
    assert!(!retry.opening_only("another cut"));
    assert!(f.repo.publish(&retry, run(vec![], false)?).await?);
    let after = f.review().await?;
    assert_eq!(after.suggestions, [uncertain]);
    let complete = f.status(None).await?;
    assert_eq!(
        complete.runs[0].requested_at_us,
        partial.runs[0].requested_at_us
    );
    assert_eq!((complete.pending(), complete.runs[0].completed), (0, 1));
    assert!(after.playback.finish_at_ms.is_none());
    assert!(f.repo.claim().await?.is_none());
    f.scan(ScanMarkers::Analyze).await?;
    assert!(!f.claim().await?.opening_only(&f.stamp()?));
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn a_season_is_priced_and_claimed_outside_a_filtered_page_only_in_its_own_series(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool, SHOWS, None).await?;
    let sibling = Uuid::now_v7();
    let elsewhere = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id)
         SELECT gen_random_uuid(),series_id,2,tmdb_series_id,library_id
         FROM season_references WHERE library_id=$1 AND tmdb_series_id=2100 AND season_number=1",
    ).bind(SHOWS).execute(&pool).await?;
    for (season, file, name) in
        [(1_i16, sibling, "Later.mkv"), (2, elsewhere, "Another.mkv")]
    {
        let media = Uuid::now_v7();
        sqlx::query(
            r#"INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,technical_metadata)
               VALUES($1,$2,$3,'episode',$4,$5,1200,'{"duration":1800}')"#,
        ).bind(file).bind(SHOWS).bind(media).bind(f.root.path().join(name).to_str()).bind(name)
         .execute(&pool).await?;
        sqlx::query(
            "INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id)
             SELECT $1,series_id,id,$2,season_number,2,tmdb_series_id
             FROM season_references WHERE library_id=$3 AND tmdb_series_id=2100 AND season_number=$4",
        ).bind(media).bind(file).bind(SHOWS).bind(season).execute(&pool).await?;
    }
    let filtered = f
        .repo
        .library(f.owner(), SHOWS, Some("Story.mkv"), None)
        .await?;
    assert_eq!((filtered.total, filtered.files.len()), (3, 1));
    let scope = filtered.files[0].season.context("season scope")?;
    assert_eq!((scope.number, scope.files), (1, 2));
    assert!(
        scope.estimated_read_bytes > 500
            && scope.estimated_read_bytes < filtered.estimated_read_bytes
    );
    let scan = |series_id, number, mode| {
        f.repo.maintain(
            f.owner(),
            SHOWS,
            MarkerMaintenance::Season {
                file_id: f.file,
                series_id,
                number,
                mode,
            },
        )
    };
    for (series, number) in [
        (scope.series_id, 2),
        (scope.series_id, 0),
        (Uuid::new_v4(), 1),
    ] {
        assert!(matches!(
            scan(series, number, ScanMarkers::Analyze).await,
            Err(MediaError::Conflict(_))
        ));
    }
    scan(scope.series_id, 1, ScanMarkers::Analyze).await?;
    let status = f.status(None).await?;
    assert_eq!(status.runs.len(), 1);
    assert_eq!(status.runs[0].scope, MarkerScope::Season);
    assert_eq!((status.runs[0].total, status.runs[0].pending), (2, 2));
    let first = f.repo.claim().await?.context("first episode")?;
    let other = f.repo.claim().await?.context("next episode")?;
    assert_eq!(first.work, MarkerWork::Analyze);
    assert_eq!(other.work, MarkerWork::Analyze);
    assert_ne!(first.file, other.file);
    assert!(
        [f.file, sibling].contains(&first.file)
            && [f.file, sibling].contains(&other.file)
    );
    scan(scope.series_id, 1, ScanMarkers::Cancel).await?;
    assert!(!f.repo.keep(&first).await?);
    assert!(!f.repo.keep(&other).await?);
    let remaining: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT file_id,kind FROM playback_marker_jobs")
            .fetch_all(&pool)
            .await?;
    assert_eq!(remaining, [(elsewhere, String::from("import"))]);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn automatic_work_skips_closed_film_maps_but_a_review_or_a_theme_can_still_use_them(
    pool: PgPool,
) -> Result<()> {
    for library in [MOVIES, SHOWS] {
        let f = Fixture::new(&pool, library, None).await?;
        f.configure(MarkerPolicy {
            analyze: true,
            ..Default::default()
        })
        .await?;
        sqlx::query("UPDATE playback_marker_jobs SET available_at=now() WHERE file_id=$1")
            .bind(f.file).execute(&pool).await?;
        let job = f.claim().await?;
        assert_eq!(job.work, MarkerWork::Import);
        let mut data = f.result(vec![])?;
        data.sidecar = Some(MarkerMap::default());
        assert!(f.repo.publish(&job, data).await?);
        if library == MOVIES {
            assert!(f.repo.claim().await?.is_none());
            assert!(
                f.repo.library(f.owner(), MOVIES, None, None).await?.files[0]
                    .season
                    .is_none()
            );
            f.scan(ScanMarkers::Analyze).await?;
        }
        let job = f.claim().await?;
        assert_eq!(job.work, MarkerWork::Analyze);
        f.scan(ScanMarkers::Cancel).await?;
    }
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn unassigned_files_are_deferred_in_bounded_groups_without_using_decoder_retries(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool, MOVIES, None).await?;
    sqlx::query(
        "INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
         SELECT gen_random_uuid(),$1,gen_random_uuid(),'movie','/delayed/'||i||'.mkv',i||'.mkv',1024
         FROM generate_series(1,10) AS i",
    ).bind(MOVIES).execute(&pool).await?;
    sqlx::query("UPDATE playback_marker_jobs SET available_at=now()-interval '1 minute' WHERE file_id<>$1")
        .bind(f.file).execute(&pool).await?;
    sqlx::query(
        "UPDATE playback_marker_jobs SET available_at=now() WHERE file_id=$1",
    )
    .bind(f.file)
    .execute(&pool)
    .await?;
    // A run of orphans cannot force an unbounded search at each poll.
    assert!(f.repo.claim().await?.is_none());
    let counts = || {
        sqlx::query_as::<_,(i64,i64)>(
        "SELECT count(*) FILTER (WHERE failure='indexing' AND available_at>now()),
                count(*) FILTER (WHERE attempts>0)
         FROM playback_marker_jobs WHERE file_id<>$1"
    ).bind(f.file).fetch_one(&pool)
    };
    assert_eq!(counts().await?, (8, 0));
    let due = f.claim().await?;
    assert_eq!(counts().await?, (10, 0));
    let status = f.status(Some(&due)).await?;
    assert_eq!((status.indexing, status.leased, status.failed), (10, 1, 0));
    assert!(status.runs.is_empty());
    assert!(f.repo.publish(&due, f.result(vec![])?).await?);
    assert!(f.repo.claim().await?.is_none());
    // A delayed catalog reference can rescue a deferred file on its next poll.
    let rescued: Uuid = sqlx::query_scalar(
        "INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id)
         SELECT media_id,library_id,id,2101,'Found',1 FROM media_files
         WHERE library_id=$1 AND id<>$2 ORDER BY id LIMIT 1 RETURNING file_id"
    ).bind(MOVIES).bind(f.file).fetch_one(&pool).await?;
    sqlx::query(
        "UPDATE playback_marker_jobs SET available_at=now() WHERE file_id=$1",
    )
    .bind(rescued)
    .execute(&pool)
    .await?;
    let job = f.repo.claim().await?.context("delayed movie")?;
    assert_eq!(job.file, rescued);
    assert_eq!(job.work, MarkerWork::Import);
    let attempts: i16 = sqlx::query_scalar(
        "SELECT attempts FROM playback_marker_jobs WHERE file_id=$1",
    )
    .bind(rescued)
    .fetch_one(&pool)
    .await?;
    assert_eq!(attempts, 1);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn review_can_preview_the_committed_map_without_blocking_the_publisher(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool, MOVIES, Some(&film_chapters())).await?;
    let original = f.import().await?;
    let mut writer = pool.begin().await?;
    sqlx::query("UPDATE playback_markers SET revision=gen_random_uuid() WHERE file_id=$1")
        .bind(f.file).execute(&mut *writer).await?;
    let reading = async {
        let page = f.review().await?;
        assert_eq!(page.revision, original.revision);
        let preview = f
            .edit(page.revision, MarkerChange::Preview { map: reviewed() })
            .await?;
        assert_eq!(preview.playback.finish_at_ms, Some(1_600_000));
        Ok::<_, anyhow::Error>(())
    };
    tokio::time::timeout(Duration::from_secs(3), reading).await??;
    writer.commit().await?;
    assert!(matches!(
        f.edit(original.revision, MarkerChange::Save { map: reviewed() })
            .await,
        Err(MediaError::Conflict(_))
    ));
    assert!(f.review().await?.saved.is_none());
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn an_administrator_can_resume_without_replacing_the_original_queue(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool, MOVIES, None).await?;
    let mut policy = MarkerPolicy {
        paused: true,
        cache_mib: 245,
        analyze: true,
        offers: false,
        ..Default::default()
    };
    f.configure(policy.clone()).await?;
    f.repo
        .maintain(
            f.owner(),
            MOVIES,
            MarkerMaintenance::Scan {
                file_id: None,
                mode: ScanMarkers::Chapters,
            },
        )
        .await?;
    let before = f.status(None).await?;
    assert!(before.policy.paused);
    assert_eq!(before.opens_in_secs, None);
    assert_eq!((before.waiting, before.pending(), before.failed), (1, 1, 0));
    assert_eq!(before.runs[0].scope, MarkerScope::Library);
    assert_eq!(before.runs[0].kind, MarkerKind::Chapters);
    assert_eq!(before.runs[0].total, 1);
    assert_eq!(before.jobs[0].attempts, 0);
    assert!(f.repo.claim().await?.is_none());
    // A second console saved an old draft after the first one paused.
    policy.cache_mib = 400;
    let stale = MarkerPolicy {
        paused: false,
        ..policy.clone()
    };
    f.repo
        .maintain(
            f.owner(),
            MOVIES,
            MarkerMaintenance::Configure { policy: stale },
        )
        .await?;
    assert_eq!(f.status(None).await?.policy, policy);
    assert!(f.repo.claim().await?.is_none());
    let resume = MarkerMaintenance::Pause { paused: false };
    f.repo.maintain(f.owner(), MOVIES, resume).await?;
    policy.paused = false;
    let stale = MarkerPolicy {
        paused: true,
        ..policy.clone()
    };
    f.repo
        .maintain(
            f.owner(),
            MOVIES,
            MarkerMaintenance::Configure { policy: stale },
        )
        .await?;
    let claimed = f.claim().await?;
    let live = f.status(Some(&claimed)).await?;
    assert_eq!(live.policy, policy);
    assert_eq!((live.waiting, live.leased), (0, 1));
    assert_eq!(live.jobs[0].state, MarkerJobState::Leased);
    let file = live
        .active
        .context("worker did not corroborate live lease")?;
    assert_eq!(file.name, "Story.mkv");
    assert_eq!(file.elapsed_secs, 11);
    assert_eq!(file.stage, MarkerStage::Chapters);
    assert!(f.status(None).await?.active.is_none());
    // A rescan of the same file replaces the original request. Its
    // predecessor cannot report activity for a new lease or earn a success.
    f.scan(ScanMarkers::Chapters).await?;
    let next = f.claim().await?;
    assert!(f.status(Some(&claimed)).await?.active.is_none());
    assert!(!f.repo.publish(&claimed, f.result(vec![])?).await?);
    assert!(f.repo.publish(&next, f.result(vec![])?).await?);
    let after = f.status(None).await?;
    assert_eq!(after.pending(), 0);
    assert!(after.jobs.is_empty());
    let first = after
        .runs
        .iter()
        .find(|r| r.scope == MarkerScope::Library)
        .unwrap();
    let last = after
        .runs
        .iter()
        .find(|r| r.scope == MarkerScope::File)
        .unwrap();
    assert_eq!(
        (first.total, first.completed, first.pending, first.failed),
        (1, 0, 0, 0)
    );
    assert_eq!(
        (last.total, last.completed, last.pending, last.failed),
        (1, 1, 0, 0)
    );
    let report = f.repo.library(f.owner(), MOVIES, None, None).await?;
    assert_eq!(
        (report.checked, report.analyzed, report.with_chapters),
        (1, 0, 0)
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn automatic_retries_final_failure_and_explicit_recovery_are_distinct(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool, MOVIES, None).await?;
    f.scan(ScanMarkers::Analyze).await?;
    for attempt in 1..=4 {
        let job = f.claim().await?;
        let leased = f.status(Some(&job)).await?;
        assert_eq!((leased.leased, leased.failed), (1, 0));
        assert_eq!(leased.jobs[0].attempts, attempt);
        if attempt == 4 {
            f.repo
                .maintain(f.owner(), MOVIES, MarkerMaintenance::RetryFailed)
                .await?;
            assert!(f.repo.keep(&job).await?);
        }
        f.repo
            .release_with(&job, Some(MarkerFailure::Decode))
            .await?;
        let status = f.status(None).await?;
        assert_eq!(status.example_issue, Some(MarkerFailure::Decode));
        assert_eq!(status.jobs[0].issue, status.example_issue);
        let failed = f
            .repo
            .library_page(f.owner(), MOVIES, None, None, true)
            .await?;
        if attempt < 4 {
            assert_eq!(
                (status.retrying, status.waiting, status.failed),
                (1, 0, 0)
            );
            assert_eq!(status.jobs[0].state, MarkerJobState::Retrying);
            assert!(
                status.jobs[0]
                    .delay_secs
                    .abs_diff(status.next_retry_secs.unwrap())
                    <= 2
            );
            assert!(
                status.next_retry_secs.unwrap() > 0
                    && status.next_retry_secs.unwrap()
                        <= 60 * u64::from(attempt).pow(2)
            );
            assert!(failed.files.is_empty());
            sqlx::query("UPDATE playback_marker_jobs SET available_at=now() WHERE file_id=$1")
                .bind(f.file).execute(&pool).await?;
        } else {
            assert_eq!((status.pending(), status.failed), (0, 1));
            assert_eq!(
                (status.runs[0].completed, status.runs[0].failed),
                (0, 1)
            );
            assert_eq!(status.jobs[0].state, MarkerJobState::Failed);
            assert_eq!(failed.files.len(), 1);
        }
    }
    f.repo
        .maintain(f.owner(), MOVIES, MarkerMaintenance::RetryFailed)
        .await?;
    let reset = f.status(None).await?;
    assert_eq!(
        (reset.jobs[0].attempts, reset.waiting, reset.failed),
        (0, 1, 0)
    );
    assert_eq!((reset.runs[0].pending, reset.runs[0].failed), (1, 0));
    let job = f.claim().await?;
    f.repo.release_with(&job, None).await?;
    let paused = f.status(None).await?;
    assert_eq!((paused.waiting, paused.leased, paused.retrying), (1, 0, 0));
    assert_eq!(paused.jobs[0].issue, None);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn status_honors_schedule_access_and_the_selected_library(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(&pool, MOVIES, None).await?;
    let show = Fixture::new(&pool, SHOWS, None).await?;
    show.scan(ScanMarkers::Chapters).await?;
    let other = show.claim().await?;
    f.scan(ScanMarkers::Chapters).await?;
    let h: i32 = sqlx::query_scalar(
        "SELECT extract(hour FROM now() AT TIME ZONE 'UTC')::int",
    )
    .fetch_one(&pool)
    .await?;
    let from = ((h + 3) % 24) as u8;
    f.configure(MarkerPolicy {
        from_hour: from,
        until_hour: (from + 4) % 24,
        ..Default::default()
    })
    .await?;
    let closed = f.status(Some(&other)).await?;
    assert!((7100..=10800).contains(&closed.opens_in_secs.unwrap()));
    assert_eq!(closed.worker, MarkerWorker::OtherWork);
    assert!(closed.active.is_none());
    assert!(f.repo.claim().await?.is_none());
    let visible = f
        .repo
        .status(f.owner(), MOVIES, &[show.file], MarkerWorker::Ready, None)
        .await?;
    assert!(visible.jobs.is_empty());
    let unknown = f
        .repo
        .status(Uuid::new_v4(), MOVIES, &[f.file], MarkerWorker::Ready, None)
        .await;
    assert!(matches!(unknown, Err(MediaError::NotFound(_))));
    let too_many = f
        .repo
        .status(f.owner(), MOVIES, &[f.file; 51], MarkerWorker::Ready, None)
        .await;
    assert!(matches!(too_many, Err(MediaError::InvalidMedia(_))));
    Ok(())
}
