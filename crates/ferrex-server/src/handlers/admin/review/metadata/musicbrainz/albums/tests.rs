use super::*;
use ferrex_core::{
    database::{
        repositories::{
            catalog::{CatalogFeatures, CatalogSource},
            content_access::PostgresContentAccessRepository,
            reviews::{Reader, Reviews},
        },
        repository_ports::content_access::ContentAccessRepository,
    },
    domain::scan::{
        actors::folder::ScannerFileFilterPolicy, catalog::MediaTools,
        orchestration::catalog::CatalogScanner,
    },
};
use music_review::{Action, Decision, Filters, Request, ReviewStage};
use sqlx::PgPool;
use std::process::Command;
use tokio::time::Instant;
use transport::{permit, retry_after};

#[test]
fn musicbrainz_search_sends_only_two_literal_fields() {
    let url = search_url("A & B", r#"One" OR "*"#).unwrap();
    assert_eq!(url.scheme(), "https");
    assert_eq!(url.host_str(), Some("musicbrainz.org"));
    assert_eq!(url.path(), "/ws/2/release/");
    let pairs = url.query_pairs().collect::<HashMap<_, _>>();
    assert_eq!(pairs.len(), 3);
    assert_eq!(pairs["limit"], "25");
    assert_eq!(
        pairs["query"],
        r#"artist:"A & B" AND release:"One\" OR \"*""#
    );
    for unsafe_text in [
        "/tmp/artist",
        r"C:\album",
        "person@example.test",
        "https://example.test",
        "\t",
        "",
    ] {
        assert!(search_url(unsafe_text, "Record").is_none());
        assert!(search_url("Artist", unsafe_text).is_none());
    }
    assert_eq!(retry_after(Some("1")), 60);
    assert_eq!(retry_after(Some("540")), 540);
    assert_eq!(retry_after(None), 60);
}

#[tokio::test]
async fn musicbrainz_cancellation_consumes_the_request_interval() {
    drop(permit(None).await.unwrap());
    let now = Instant::now();
    drop(permit(None).await.unwrap());
    assert!(now.elapsed() >= Duration::from_secs(1));
}

struct Fixture {
    ids: Vec<Uuid>,
    calls: Mutex<Vec<Url>>,
    count: u64,
    failed: bool,
    failure_status: Status,
    missing: Option<(Uuid, Status, u16)>,
    stop_after: Option<usize>,
    retry_after: i32,
}

impl Fixture {
    fn new(ids: &[Uuid]) -> Self {
        Self {
            ids: ids.into(),
            calls: Mutex::default(),
            count: ids.len() as u64,
            failed: false,
            failure_status: Status::Http,
            missing: None,
            stop_after: None,
            retry_after: 420,
        }
    }
}

fn release(id: Uuid) -> Value {
    let credit = json!([{"name":"Duo","artist":{"id":Uuid::from_u128(3)}}]);
    let medium = |disc: u16| {
        json!({"position":disc,"format":"CD","track-count":1,"tracks":[{
            "position":1,"length":1000,"title":format!("Song {disc}"),"artist-credit":credit,
            "id":Uuid::from_u128(40+disc as u128),"recording":{"id":Uuid::from_u128(50+disc as u128)}
        }]})
    };
    json!({"id":id,"title":"Pair","artist-credit":credit,"date":"2002-03-12","country":"DE",
        "release-group":{"id":Uuid::from_u128(11)},"status":"Official",
        "label-info":[{"label":{"name":"Example"},"catalog-number":"D-23"}],
        "media":[medium(1),medium(2)]})
}

#[async_trait::async_trait]
impl Source for Fixture {
    async fn get(&self, _: &Work, url: Url) -> Reply<Value> {
        self.calls.lock().await.push(url.clone());
        if url.path() == "/ws/2/release/" {
            let rows = self
                .ids
                .iter()
                .map(|id| json!({"id":id}))
                .collect::<Vec<_>>();
            return Ok(json!({"count":self.count,"offset":0,"releases":rows}));
        }
        if self.failed
            || self.calls.lock().await.len()
                > self.stop_after.unwrap_or(usize::MAX)
        {
            if self.failure_status == Status::Tls {
                return Err(transport::connection_failure(Status::Tls));
            }
            return Err(Failure::Failed(
                self.failure_status,
                Some(503),
                Some(self.retry_after),
            ));
        }
        let id = self.ids.iter().find(|id| url == release_url(**id)).unwrap();
        if let Some((missing, status, code)) = self.missing
            && missing == *id
        {
            return Err(Failure::Failed(status, Some(code), None));
        }
        Ok(release(*id))
    }
}

async fn library(
    pool: &PgPool,
    root: &std::path::Path,
    tagged: Option<Uuid>,
) -> anyhow::Result<(
    PostgresCatalogRepository,
    CatalogScanner,
    CatalogSource,
    AuthorizedCorpus,
)> {
    let directory = root.join("Private");
    std::fs::create_dir(&directory)?;
    for disc in [1, 2] {
        let mut make = Command::new("ffmpeg");
        make.current_dir(&directory).args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=d=1",
            "-metadata",
            "artist=Duo",
            "-metadata",
            "album_artist=Duo",
            "-metadata",
            "album=Pair",
            "-metadata",
            &format!("title=Song {disc}"),
            "-metadata",
            &format!("disc={disc}/2"),
            "-metadata",
            "track=1/1",
        ]);
        if let Some(id) = tagged {
            make.args(["-metadata", &format!("MUSICBRAINZ_ALBUMID={id}")]);
        }
        assert!(
            make.arg(format!("Never Send {disc}.flac"))
                .status()?
                .success()
        );
    }
    let listener = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,'listener','Listener')")
        .bind(listener).execute(pool).await?;
    let access = PostgresContentAccessRepository::new(pool.clone());
    let repo = PostgresCatalogRepository::new(pool.clone()).with_features(
        CatalogFeatures {
            music: true,
            ..Default::default()
        },
    );
    let lib = repo
        .register(
            &access.resolve_corpus(listener).await?,
            root,
            &RegisterLibrary {
                name: "Fixture".into(),
                family: LibraryFamily::Music,
                roots: vec!["Private".into()],
                watch_for_changes: false,
            },
        )
        .await?
        .id;
    let corpus = access.resolve_corpus(listener).await?;
    let source = repo.scan_source(&corpus, lib).await?;
    let scanner = CatalogScanner::new(
        repo.clone(),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );
    Ok((repo, scanner, source, corpus))
}

async fn enable(pool: &PgPool, enabled: bool) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE libraries SET music_lookup=$1 WHERE library_type='music'",
    )
    .bind(enabled)
    .execute(pool)
    .await?;
    Ok(())
}

async fn covers(pool: &PgPool) -> anyhow::Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT release_id FROM catalog_music_cover_candidates",
    )
    .fetch_all(pool)
    .await?)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn musicbrainz_scans_are_local_and_release_choices_are_reversible(
    pool: PgPool,
) -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let (repo, scanner, source, corpus) =
        library(&pool, &temp.path().canonicalize()?, None).await?;
    assert_eq!(scanner.full(&source).await?.published, 2);
    assert!(
        repo.music_reference_allowed(&corpus, source.id.0)
            .await
            .is_err()
    );
    assert!(repo.next_music_lookup().await?.is_none());
    enable(&pool, true).await?;
    repo.music_reference_allowed(&corpus, source.id.0).await?;
    assert!(
        repo.music_reference_allowed(&corpus, Uuid::new_v4())
            .await
            .is_err()
    );
    assert!(repo.next_music_lookup().await?.is_none());
    scanner.full(&source).await?;
    let work = repo.next_music_lookup().await?.unwrap();
    assert!(repo.music_lookup_allowed(&work).await?);
    assert_eq!(work.members.len(), 2);
    let id = Uuid::new_v4();
    let single = Fixture::new(&[id]);
    let result = lookup(&single, &work).await.unwrap();
    assert_eq!(result.album.chosen, Some(id), "{:?}", result.album);
    assert_eq!(
        single.calls.lock().await.as_slice(),
        [search_url("Duo", "Pair").unwrap(), release_url(id)]
    );
    enable(&pool, false).await?;
    assert!(!repo.music_lookup_allowed(&work).await?);
    assert!(matches!(
        permit(Some((&repo, &work))).await,
        Err(Failure::Cancelled)
    ));
    assert!(repo.save_music_lookup(&work, Some(result)).await.is_err());
    enable(&pool, true).await?;
    assert!(!repo.music_lookup_allowed(&work).await?);
    scanner.full(&source).await?;
    assert!(!repo.music_lookup_allowed(&work).await?);
    let work = repo.next_music_lookup().await?.unwrap();
    let mut other = release(id);
    other["country"] = json!("GB");
    other["artist-credit"][0]["name"] = json!("Another Duo");
    other["media"][0]["tracks"][0]["artist-credit"][0]["name"] = json!("Guest");
    let (different, _) = compare::candidate(&work, id, &other).unwrap();
    assert!(
        different
            .differences
            .iter()
            .any(|v| v.contains("Album credits"))
    );
    assert!(
        different
            .differences
            .iter()
            .any(|v| v.contains("Track 1.1"))
    );
    let mut partial = release(id);
    partial["media"].as_array_mut().unwrap().pop();
    let (candidate, _) = compare::candidate(&work, id, &partial).unwrap();
    assert!(!candidate.selectable && !candidate.differences.is_empty());
    let mut wrong = release(id);
    wrong["media"][1]["tracks"][0]["length"] = json!(99000);
    assert!(!compare::candidate(&work, id, &wrong).unwrap().0.selectable);
    wrong["media"][1]["tracks"][0]["length"] = json!(1000);
    wrong["media"][1]["tracks"][0]["title"] = json!("Different");
    assert!(
        !compare::candidate(&work, id, &wrong)
            .unwrap()
            .0
            .differences
            .is_empty()
    );
    let mut limited = Fixture::new(&[id]);
    limited.count = 9;
    assert!(
        lookup(&limited, &work)
            .await
            .unwrap()
            .album
            .chosen
            .is_none()
    );
    let two = Fixture::new(&[id, Uuid::new_v4()]);
    let result = lookup(&two, &work).await.unwrap();
    assert!(result.album.chosen.is_none());
    assert!(result.album.candidates[0].edition.contains("D-23"));
    repo.save_music_lookup(&work, Some(result)).await?;
    assert!(covers(&pool).await?.is_empty());
    let counts = Reviews::new(pool.clone())
        .music_matches(Reader {
            account: corpus.account_id(),
            library: Some(source.id.0),
        })
        .await?;
    assert_eq!(counts, [(source.id.0, "Fixture".into(), 1, 0)]);
    let mut request = Request {
        filters: None,
        library: source.id.0,
        after: None,
        query: None,
        decided: false,
        decision: None,
    };
    let pending = repo.review_music(&corpus, &request).await?;
    assert_eq!(pending.items.len(), 1);
    assert_eq!(pending.items[0].tracks.len(), 2);
    assert_eq!(pending.filters, Some(Filters::default()));
    let ready = Filters {
        stage: Some(ReviewStage::Ready),
        missing_cover: true,
    };
    request.filters = Some(ready);
    request.query = Some("duo".into());
    let with_choices = repo.review_music(&corpus, &request).await?;
    assert_eq!(with_choices.filters, Some(ready));
    assert_eq!(with_choices.items, pending.items);
    assert!(!with_choices.lookup_disabled);
    enable(&pool, false).await?;
    let off = repo.review_music(&corpus, &request).await?;
    assert!(off.lookup_disabled && off.items.is_empty());
    request.filters = None;
    assert_eq!(
        repo.review_music(&corpus, &request).await?.items,
        pending.items
    );
    enable(&pool, true).await?;
    request.filters = Some(ready);
    request.after = Some(work.album);
    assert!(repo.review_music(&corpus, &request).await?.items.is_empty());
    request.after = None;
    request.filters = Some(Filters {
        stage: Some(ReviewStage::Waiting),
        ..ready
    });
    assert!(repo.review_music(&corpus, &request).await?.items.is_empty());
    let picture=sqlx::query("INSERT INTO catalog_artwork(library_id,item_id,slot,revision,provenance,fingerprint,jpeg,width,height)
        VALUES($1,$2,'cover',1,'sidecar','local',$3,48,48)")
        .bind(source.id.0).bind(work.album).bind(vec![1u8]).execute(&pool).await?;
    assert_eq!(picture.rows_affected(), 1);
    request.filters = Some(ready);
    assert!(repo.review_music(&corpus, &request).await?.items.is_empty());
    request.filters = Some(Filters {
        missing_cover: false,
        ..ready
    });
    assert_eq!(
        repo.review_music(&corpus, &request).await?.items,
        pending.items
    );
    request.decided = true;
    assert!(repo.review_music(&corpus, &request).await.is_err());
    request.decided = false;
    request.filters = None;
    sqlx::query("DELETE FROM catalog_artwork WHERE library_id=$1 AND item_id=$2 AND slot='cover'")
        .bind(source.id.0).bind(work.album).execute(&pool).await?;
    for term in ["aiR", " dUo "] {
        request.query = Some(term.into());
        assert_eq!(repo.review_music(&corpus, &request).await?, pending);
        request.after = Some(work.album);
        assert!(repo.review_music(&corpus, &request).await?.items.is_empty());
        request.after = None;
    }
    for term in ["%", "_", "Song 1", "No local match"] {
        request.query = Some(term.into());
        assert!(repo.review_music(&corpus, &request).await?.items.is_empty());
    }
    request.query = None;
    let decide = |revision, action| {
        Some(Decision {
            album: work.album,
            revision,
            action,
        })
    };
    let revision = pending.items[0].revision;
    request.decision = decide(revision, Action::Choose(Uuid::new_v4()));
    assert!(repo.review_music(&corpus, &request).await.is_err());
    request.decision = decide(revision, Action::Choose(id));
    request.decided = true;
    for invalid in [" ".into(), "two\nlines".into(), "語".repeat(86)] {
        request.query = Some(invalid);
        assert!(repo.review_music(&corpus, &request).await.is_err());
    }
    request.query = Some("PAIR".into());
    let chosen = repo.review_music(&corpus, &request).await?;
    request.query = None;
    assert_eq!(chosen.items[0].chosen, Some(id));
    assert!(repo.review_music(&corpus, &request).await.is_err());
    assert_eq!(covers(&pool).await?, [id]);
    let notes = sqlx::query_scalar::<_, String>(
        "SELECT notes#>>'{music,release_id}' FROM catalog_display_notes
        WHERE item_id=ANY($1) ORDER BY item_id",
    )
    .bind(vec![work.album, work.members[0].item, work.members[1].item])
    .fetch_all(&pool)
    .await?;
    assert_eq!(notes, vec![id.to_string(); 3]);
    let originals: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM catalog_media_notes
        WHERE notes#>>'{music,release_id}' IS NOT NULL",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(originals, 0);
    // A cover publication advances the album independently of the match.
    sqlx::query("UPDATE catalog_items SET title=title WHERE id=$1")
        .bind(work.album)
        .execute(&pool)
        .await?;
    request.decision = decide(chosen.items[0].revision, Action::Undo);
    assert!(repo.review_music(&corpus, &request).await.is_err());
    request.decision = None;
    let refreshed = repo.review_music(&corpus, &request).await?;
    request.decision = decide(refreshed.items[0].revision, Action::Undo);
    request.decided = false;
    let undone = repo.review_music(&corpus, &request).await?;
    assert_eq!(undone.items[0].chosen, None);
    assert!(covers(&pool).await?.is_empty());
    scanner.full(&source).await?;
    let cached = repo.next_music_lookup().await?.unwrap();
    assert!(cached.cached);
    repo.save_music_lookup(&cached, None).await?;
    assert!(repo.next_music_lookup().await?.is_none());
    request.decision = decide(undone.items[0].revision, Action::Skip);
    assert!(repo.review_music(&corpus, &request).await.is_err());
    request.decision = None;
    let page = repo.review_music(&corpus, &request).await?;
    request.decision = decide(page.items[0].revision, Action::Skip);
    request.decided = true;
    let skipped = repo.review_music(&corpus, &request).await?;
    assert!(skipped.items[0].skipped);
    request.decision = decide(skipped.items[0].revision, Action::Undo);
    request.decided = false;
    assert_eq!(repo.review_music(&corpus, &request).await?.items.len(), 1);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn musicbrainz_exact_release_backoff_and_revision_fence(
    pool: PgPool,
) -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let id = Uuid::new_v4();
    let (repo, scanner, source, corpus) =
        library(&pool, &temp.path().canonicalize()?, Some(id)).await?;
    scanner.full(&source).await?;
    assert!(repo.next_music_lookup().await?.is_none());
    assert_eq!(covers(&pool).await?, [id]);
    enable(&pool, true).await?;
    scanner.full(&source).await?;
    let work = repo.next_music_lookup().await?.unwrap();
    let mut fixture = Fixture::new(&[id]);
    fixture.failed = true;
    let failure = lookup(&fixture, &work).await.unwrap();
    assert_eq!(fixture.calls.lock().await.as_slice(), [release_url(id)]);
    assert_eq!(failure.retry_seconds, Some(420));
    let d = failure.album.diagnostic.as_ref().unwrap();
    assert_eq!(
        (d.stage, d.status, d.http_status),
        (Stage::Release, Status::Http, Some(503))
    );
    assert!(failure.album.chosen.is_none());
    repo.save_music_lookup(&work, Some(failure)).await?;
    let mut request = Request {
        filters: None,
        library: source.id.0,
        query: None,
        after: None,
        decision: None,
        decided: false,
    };
    let page = repo.review_music(&corpus, &request).await?;
    let album = &page.items[0];
    assert!(album.diagnostic.as_ref().unwrap().retry_at.is_some());
    request.filters = Some(Filters {
        stage: Some(ReviewStage::Waiting),
        missing_cover: true,
    });
    assert_eq!(
        repo.review_music(&corpus, &request).await?.items,
        page.items
    );
    request.filters = Some(Filters {
        stage: Some(ReviewStage::Ready),
        missing_cover: false,
    });
    assert!(repo.review_music(&corpus, &request).await?.items.is_empty());
    request.filters = None;
    request.decision = Some(Decision {
        album: album.album,
        revision: album.revision,
        action: Action::Retry,
    });
    assert!(repo.review_music(&corpus, &request).await.is_err());
    assert!(repo.next_music_lookup().await?.is_none());
    sqlx::query("UPDATE catalog_music_matches SET retry_at=now()")
        .execute(&pool)
        .await?;
    let retry = repo.next_music_lookup().await?.unwrap();
    assert_eq!(retry.failures, 1);
    let mut stopped = lookup(&fixture, &retry).await.unwrap();
    stopped.retry_seconds = None;
    stopped.album.diagnostic =
        Some(Diagnostic::new(Stage::Release, Status::Tls));
    repo.save_music_lookup(&retry, Some(stopped)).await?;
    assert!(repo.next_music_lookup().await?.is_none());
    request.decision = None;
    let page = repo.review_music(&corpus, &request).await?;
    request.decision = Some(Decision {
        album: retry.album,
        revision: page.items[0].revision,
        action: Action::Retry,
    });
    let page = repo.review_music(&corpus, &request).await?;
    assert!(
        page.items[0]
            .diagnostic
            .as_ref()
            .unwrap()
            .retry_at
            .is_some()
    );
    let retry = repo.music_job(true).await?.unwrap();
    fixture.failed = false;
    let result = lookup(&fixture, &retry).await.unwrap();
    assert_eq!(result.album.chosen, Some(id));
    sqlx::query("UPDATE catalog_items SET title_pinned=true WHERE id=$1")
        .bind(retry.members[0].item)
        .execute(&pool)
        .await?;
    assert!(!repo.music_lookup_allowed(&retry).await?);
    assert!(repo.save_music_lookup(&retry, Some(result)).await.is_err());
    sqlx::query("UPDATE catalog_items SET title_pinned=false WHERE id=$1")
        .bind(retry.members[0].item)
        .execute(&pool)
        .await?;
    let fresh = repo.next_music_lookup().await?.unwrap();
    let verified = lookup(&fixture, &fresh).await.unwrap();
    repo.save_music_lookup(&fresh, Some(verified)).await?;
    let matched: Uuid =
        sqlx::query_scalar("SELECT chosen FROM catalog_music_matches")
            .fetch_one(&pool)
            .await?;
    assert_eq!(matched, id);
    let target = ItemRef {
        library: source.id,
        item: ItemId(work.album),
    };
    let detail = repo.detail(&corpus, target).await?;
    let overview = detail.overview.unwrap();
    assert_eq!(overview.match_status.as_deref(), Some("Edition matched"));
    sqlx::query(
        "INSERT INTO catalog_music_fronts
        (library_id,item_id,release_id,retry_at)
        VALUES ($1,$2,$3,now()+interval '1 hour')",
    )
    .bind(source.id.0)
    .bind(work.album)
    .bind(id)
    .execute(&pool)
    .await?;
    request.decision = None;
    request.decided = true;
    let page = repo.review_music(&corpus, &request).await?;
    let album = &page.items[0];
    assert_eq!(album.chosen, Some(id));
    let cover = album.cover.as_ref().unwrap();
    assert_eq!(cover.status, Status::CoverMiss);
    assert!(cover.retry_at.is_some());
    sqlx::query("UPDATE catalog_music_fronts SET release_id=$1")
        .bind(Uuid::new_v4())
        .execute(&pool)
        .await?;
    let page = repo.review_music(&corpus, &request).await?;
    assert!(page.items[0].cover.is_none());
    sqlx::query(
        "UPDATE catalog_assets SET probe_notes=probe_notes-'exact_release'",
    )
    .execute(&pool)
    .await?;
    assert!(covers(&pool).await?.is_empty());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn musicbrainz_interrupted_tls_waits_and_preserves_manual_decisions(
    pool: PgPool,
) -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let id = Uuid::new_v4();
    let (repo, scanner, source, corpus) =
        library(&pool, &temp.path().canonicalize()?, Some(id)).await?;
    enable(&pool, true).await?;
    scanner.full(&source).await?;
    let work = repo.next_music_lookup().await?.unwrap();
    let mut provider = Fixture::new(&[id]);
    provider.failed = true;
    provider.failure_status = Status::Tls;

    // Reproduce the old cache entry. It must not require a metadata edit
    // or removal and re-addition of the library.
    let mut broken = lookup(&provider, &work).await.unwrap();
    broken.retry_seconds = None;
    repo.save_music_lookup(&work, Some(broken)).await?;
    assert!(repo.next_music_lookup().await?.is_none());
    scanner.full(&source).await?;
    let retry = repo.next_music_lookup().await?.unwrap();
    assert!(!retry.cached);
    let interrupt = lookup(&provider, &retry).await.unwrap();
    assert_eq!(interrupt.retry_seconds, Some(900));
    assert_eq!(
        interrupt.album.diagnostic.as_ref().unwrap().status,
        Status::Tls
    );
    assert!(interrupt.album.chosen.is_none());
    repo.save_music_lookup(&retry, Some(interrupt)).await?;
    assert!(repo.next_music_lookup().await?.is_none());

    // Repeated scans cannot defeat the persisted cooldown.
    scanner.full(&source).await?;
    let hit = repo.next_music_lookup().await?.unwrap();
    assert!(hit.cached);
    repo.save_music_lookup(&hit, None).await?;
    assert!(repo.next_music_lookup().await?.is_none());
    sqlx::query("UPDATE catalog_music_matches SET retry_at=now()")
        .execute(&pool)
        .await?;
    let due = repo.next_music_lookup().await?.unwrap();
    provider.failed = false;
    let success = lookup(&provider, &due).await.unwrap();
    assert_eq!(success.album.chosen, Some(id));

    // A decision made before the reply commits is authoritative. Even
    // though the last failure still says TLS, Skip survives a fresh scan.
    let mut request = Request {
        library: source.id.0,
        filters: None,
        query: None,
        after: None,
        decision: None,
        decided: false,
    };
    let page = repo.review_music(&corpus, &request).await?;
    request.decision = Some(Decision {
        album: due.album,
        revision: page.items[0].revision,
        action: Action::Skip,
    });
    repo.review_music(&corpus, &request).await?;
    assert!(repo.save_music_lookup(&due, Some(success)).await.is_err());
    scanner.full(&source).await?;
    let skipped = repo.next_music_lookup().await?.unwrap();
    assert!(skipped.cached);
    repo.save_music_lookup(&skipped, None).await?;
    request.decision = None;
    request.decided = true;
    let page = repo.review_music(&corpus, &request).await?;
    assert!(page.items[0].skipped && page.items[0].chosen.is_none());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn musicbrainz_due_retries_cannot_starve_unvisited_albums(
    pool: PgPool,
) -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let (repo, scanner, source, _) = library(&pool, &root, None).await?;
    assert!(
        Command::new("ffmpeg")
            .current_dir(root.join("Private"))
            .args([
                "-nostdin",
                "-v",
                "error",
                "-i",
                "Never Send 1.flac",
                "-metadata",
                "album=Another",
                "-c",
                "copy",
                "other.flac"
            ])
            .status()?
            .success()
    );
    enable(&pool, true).await?;
    scanner.full(&source).await?;
    let first = repo.music_job(false).await?.unwrap();
    let mut fixture = Fixture::new(&[Uuid::new_v4()]);
    fixture.failed = true;
    let failed = lookup(&fixture, &first).await.unwrap();
    repo.save_music_lookup(&first, Some(failed)).await?;
    sqlx::query("UPDATE catalog_music_matches SET retry_at=now()")
        .execute(&pool)
        .await?;
    assert_eq!(repo.music_job(true).await?.unwrap().album, first.album);
    let fresh = repo.music_job(false).await?.unwrap();
    assert_ne!(fresh.album, first.album);
    repo.save_music_lookup(
        &fresh,
        Some(lookup(&fixture, &fresh).await.unwrap()),
    )
    .await?;
    assert_eq!(repo.music_job(false).await?.unwrap().album, first.album);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn musicbrainz_missing_edition_preserves_other_choices_for_review(
    pool: PgPool,
) -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let (repo, scanner, source, _) =
        library(&pool, &temp.path().canonicalize()?, None).await?;
    enable(&pool, true).await?;
    scanner.full(&source).await?;
    let work = repo.next_music_lookup().await?.unwrap();
    let ids = [Uuid::new_v4(), Uuid::new_v4()];
    for (status, code) in [
        (Status::Http, 301),
        (Status::Http, 404),
        (Status::Http, 410),
        (Status::Parse, 200),
        (Status::TooLarge, 200),
    ] {
        let mut service = Fixture::new(&ids);
        service.missing = Some((ids[0], status, code));
        let comparison = lookup(&service, &work).await.unwrap();
        assert_eq!(
            service.calls.lock().await.as_slice(),
            [
                search_url("Duo", "Pair").unwrap(),
                release_url(ids[0]),
                release_url(ids[1])
            ]
        );
        assert!(comparison.retry_seconds.is_none());
        assert!(comparison.album.chosen.is_none());
        let diagnostic = comparison.album.diagnostic.as_ref().unwrap();
        assert_eq!(
            (diagnostic.stage, diagnostic.status, diagnostic.http_status),
            (Stage::Release, status, Some(code))
        );
        assert_eq!(
            ferrex_console::review::albums::release_problem(diagnostic),
            Some(comparison.album.reason.as_str())
        );
        let [remaining] = comparison.album.candidates.as_slice() else {
            panic!("expected the other edition")
        };
        assert!(remaining.selectable && remaining.differences.is_empty());
        assert_eq!(remaining.id, ids[1]);
        assert!(comparison.choices.get(ids[1].to_string()).is_some());
    }
    // A provider refusal is about the request itself. Stop immediately.
    let mut service = Fixture::new(&ids);
    service.missing = Some((ids[0], Status::Http, 403));
    let refused = lookup(&service, &work).await.unwrap();
    assert_eq!(service.calls.lock().await.len(), 2);
    assert!(
        refused.album.candidates.is_empty() && refused.album.chosen.is_none()
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn musicbrainz_retry_resumes_only_missing_editions_and_preserves_ambiguity(
    pool: PgPool,
) -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let (repo, scanner, source, _) =
        library(&pool, &temp.path().canonicalize()?, None).await?;
    enable(&pool, true).await?;
    scanner.full(&source).await?;
    let ids = [Uuid::new_v4(), Uuid::new_v4()];
    let mut service = Fixture::new(&ids);
    // A search from a previous version saved the IDs, but no editions.
    service.failed = true;
    let first = repo.next_music_lookup().await?.unwrap();
    let failed = lookup(&service, &first).await.unwrap();
    repo.save_music_lookup(&first, Some(failed)).await?;
    sqlx::query(
        "UPDATE catalog_music_matches SET retry_at=now(), failures=12,
        choices=choices #- '{_search_v1,misses}'",
    )
    .execute(&pool)
    .await?;
    let work = repo.next_music_lookup().await?.unwrap();
    let mut service = Fixture::new(&ids);
    service.stop_after = Some(1);
    service.retry_after = RETRY;
    let interrupted = lookup(&service, &work).await.unwrap();
    assert_eq!(
        service.calls.lock().await.as_slice(),
        [release_url(ids[0]), release_url(ids[1])]
    );
    assert_eq!(interrupted.retry_seconds, Some(RETRY));
    assert_eq!(interrupted.album.candidates.len(), 1);
    assert!(interrupted.album.chosen.is_none());
    repo.save_music_lookup(&work, Some(interrupted)).await?;
    sqlx::query("UPDATE catalog_music_matches SET retry_at=now()")
        .execute(&pool)
        .await?;
    let retry = repo.next_music_lookup().await?.unwrap();
    let fresh = Fixture::new(&ids);
    let comparison = lookup(&fresh, &retry).await.unwrap();
    assert_eq!(fresh.calls.lock().await.as_slice(), [release_url(ids[1])]);
    assert_eq!(
        comparison
            .album
            .candidates
            .iter()
            .map(|v| v.id)
            .collect::<Vec<_>>(),
        ids
    );
    assert!(comparison.album.chosen.is_none());
    assert_eq!(
        comparison.album.diagnostic.unwrap().status,
        Status::Uncertain
    );
    assert_eq!(comparison.choices.as_object().unwrap().len(), 2);
    assert!(comparison.choices.get("_search_v1").is_none());

    // A stale or incomplete cache must lead to an ordinary full comparison.
    sqlx::query("UPDATE catalog_music_matches SET choices=jsonb_set(choices,'{_search_v1,started}','0')")
        .execute(&pool).await?;
    let expired = repo.next_music_lookup().await?.unwrap();
    let fresh = Fixture::new(&ids);
    let comparison = lookup(&fresh, &expired).await.unwrap();
    assert_eq!(fresh.calls.lock().await.len(), 3);
    assert!(comparison.album.chosen.is_none());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn musicbrainz_search_survives_a_busy_release_endpoint(
    pool: PgPool,
) -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let (repo, scanner, source, _) =
        library(&pool, &temp.path().canonicalize()?, None).await?;
    enable(&pool, true).await?;
    scanner.full(&source).await?;
    let id = Uuid::new_v4();
    let mut service = Fixture::new(&[id]);
    service.failed = true;
    let mut first = repo.next_music_lookup().await?.unwrap();
    first.failures = 12;
    let result = lookup(&service, &first).await.unwrap();
    assert_eq!(result.retry_seconds, Some(420));
    assert!(result.choices.get("_search_v1").is_some());
    assert!(result.album.chosen.is_none());
    repo.save_music_lookup(&first, Some(result)).await?;
    sqlx::query("UPDATE catalog_music_matches SET retry_at=now()")
        .execute(&pool)
        .await?;
    let retry = repo.next_music_lookup().await?.unwrap();
    let mut busy = Fixture::new(&[id]);
    busy.failed = true;
    busy.retry_after = RETRY;
    let response = lookup(&busy, &retry).await.unwrap();
    assert_eq!(response.retry_seconds, Some(2 * RETRY));
    assert_eq!(busy.calls.lock().await.as_slice(), [release_url(id)]);
    busy.retry_after = 100_000;
    assert_eq!(
        lookup(&busy, &retry).await.unwrap().retry_seconds,
        Some(100_000)
    );
    sqlx::query("UPDATE catalog_music_matches SET choices=jsonb_set(choices,'{_search_v1,misses}','255')")
        .execute(&pool).await?;
    let stuck = repo.next_music_lookup().await?.unwrap();
    busy.retry_after = RETRY;
    let deferred = lookup(&busy, &stuck).await.unwrap();
    assert_eq!(deferred.retry_seconds, Some(4 * 60 * 60));
    assert_eq!(deferred.choices["_search_v1"]["misses"], 255);
    busy.failure_status = Status::ProviderBusy;
    let retrying = lookup(&busy, &stuck).await.unwrap();
    assert_eq!(retrying.retry_seconds, Some(3600));
    assert!(retrying.album.chosen.is_none());
    busy.retry_after = 8100;
    assert_eq!(
        lookup(&busy, &stuck).await.unwrap().retry_seconds,
        Some(8100)
    );
    let good = Fixture::new(&[id]);
    let recovered = lookup(&good, &retry).await.unwrap();
    assert_eq!(good.calls.lock().await.as_slice(), [release_url(id)]);
    assert_eq!(recovered.album.chosen, Some(id));
    assert!(recovered.retry_seconds.is_none());
    assert!(recovered.choices.get("_search_v1").is_none());
    repo.save_music_lookup(&retry, Some(recovered)).await?;
    assert!(repo.next_music_lookup().await?.is_none());
    Ok(())
}
