use super::super::{CatalogScanner, ScanState};
use super::*;
use crate::{
    api::types::catalog::{
        ArtSlot, ArtworkRequest, ItemId, ItemRef, LibraryFamily,
        RegisterLibrary,
    },
    database::{
        repositories::{
            catalog::{CatalogFeatures, CatalogSource},
            content_access::PostgresContentAccessRepository,
        },
        repository_ports::content_access::ContentAccessRepository,
    },
    domain::scan::{
        actors::folder::ScannerFileFilterPolicy, catalog::MediaTools,
    },
};
use sqlx::PgPool;
use std::{io::Cursor, path::Path, process::Command, sync::Arc};
use tokio::sync::Notify;
use uuid::Uuid;

const RELEASE: &str = "e8000000-0000-4000-8000-000000000001";

fn jpeg(size: u32) -> Vec<u8> {
    let mut data = Cursor::new(Vec::new());
    image::RgbImage::from_pixel(size, size, image::Rgb([45, 15, 90]))
        .write_to(&mut data, image::ImageFormat::Jpeg)
        .unwrap();
    data.into_inner()
}

#[tokio::test]
async fn only_archive_thumbnails_for_the_requested_release() {
    let release = Uuid::parse_str(RELEASE).unwrap();
    let path = format!("mbid-{release}/mbid-{release}-123-500.jpg");
    for base in [
        "https://archive.org/download/",
        "https://s3.us.archive.org/",
        "https://ia801205.us.archive.org/17/items/",
        "https://dn710120.ca.archive.org/0/items/",
    ] {
        for suffix in ["123-500.jpg", "123_thumb500.jpg"] {
            let target =
                format!("{base}mbid-{release}/mbid-{release}-{suffix}");
            assert_eq!(protocol::redirect(&target, release), Some("123"));
        }
        for invalid in [
            "123_thumb250.jpg",
            "123_thumb1200.jpg",
            "_thumb500.jpg",
            "123.jpg",
            "123_thumb500.jpg?x",
            "123_thumb500.jpg/x",
            "123-500_thumb500.jpg",
            "123_Thumb500.jpg",
            "123%5fthumb500.jpg",
        ] {
            let target =
                format!("{base}mbid-{release}/mbid-{release}-{invalid}");
            assert_eq!(protocol::redirect(&target, release), None);
        }
    }
    for base in [
        "http://archive.org/download/",
        "https://archive.org:443/download/",
        "https://me@archive.org/download/",
        "https://archive.org.example/download/",
        "https://example.archive.org/17/items/",
        "https://ia99999.us.archive.org.example/1/items/",
        "https://archive.org/download/../download/",
        "https://127.0.0.1/download/",
        "//archive.org/download/",
    ] {
        assert!(
            protocol::redirect(&format!("{base}{path}"), release).is_none()
        );
    }
    for suffix in ["?key=1", "#foo", "/..", "%00", "/extra"] {
        assert!(
            protocol::redirect(
                &format!("https://archive.org/download/{path}{suffix}"),
                release
            )
            .is_none()
        );
    }
    assert!(
        protocol::redirect(
            &format!("https://archive.org/download/{path}"),
            Uuid::new_v4()
        )
        .is_none()
    );
    for bytes in [
        vec![],
        b"<svg/>".to_vec(),
        vec![0xff, 0xd8, 0xff, 0xd9],
        vec![0; 2097153],
        jpeg(501),
    ] {
        assert!(protocol::normalize(bytes).await.is_err());
    }
    let (_, width, height) = protocol::normalize(jpeg(500)).await.unwrap();
    assert_eq!((width, height), (500, 500));
}

#[derive(Debug, Default)]
struct Fixture {
    urls: Mutex<Vec<String>>,
    entered: Notify,
    release: Notify,
    wait: bool,
    redirect: bool,
    offline: bool,
}

#[async_trait::async_trait]
impl Transport for Arc<Fixture> {
    async fn fetch(&self, url: &str) -> Result<Reply, Failure> {
        self.urls.lock().await.push(url.to_owned());
        if self.wait {
            self.entered.notify_one();
            self.release.notified().await;
        }
        if self.offline {
            return Err(Failure::Unavailable(900));
        }
        if self.redirect && url.starts_with("https://coverartarchive.org/") {
            return Ok(Reply::Redirect(format!(
                "https://archive.org/download/mbid-{RELEASE}/mbid-{RELEASE}-123-500.jpg"
            )));
        }
        if self.redirect && url.starts_with("https://archive.org/download/") {
            return Ok(Reply::Redirect(format!(
                "https://dn710604.ca.archive.org/0/items/mbid-{RELEASE}/mbid-{RELEASE}-123_thumb500.jpg"
            )));
        }
        Ok(Reply::Jpeg(jpeg(24)))
    }
}

fn scanner(
    repo: &PostgresCatalogRepository,
    fixture: Option<Arc<Fixture>>,
) -> CatalogScanner {
    let mut scan = CatalogScanner::new(
        repo.clone(),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );
    scan.archive = fixture.map(|transport| {
        Arc::new(Archive {
            transport: Box::new(transport),
            pace: Mutex::default(),
            background: Default::default(),
        })
    });
    scan
}

fn silent_track(root: &Path) {
    silent_release(root, "Test", RELEASE)
}
fn silent_release(root: &Path, album: &str, release: &str) {
    let result = Command::new("ffmpeg")
        .current_dir(root)
        .args([
            "-hide_banner",
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=d=0.3",
            "-metadata",
            &format!("album={album}"),
            "-metadata",
            "artist=Example",
            "-metadata",
            "album_artist=Example",
            "-metadata",
            &format!("MUSICBRAINZ_ALBUMID={release}"),
            "Track.flac",
        ])
        .status()
        .unwrap();
    assert!(result.success());
}

async fn count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM catalog_artwork")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn published(pool: &PgPool) -> (Uuid, i64, String) {
    sqlx::query_as(
        "SELECT a.item_id,a.revision,a.provenance FROM catalog_artwork a
        JOIN catalog_items i ON i.library_id=a.library_id AND i.id=a.item_id
        WHERE i.kind='music.release' AND NOT a.pinned",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn archive_recovery_local_priority_and_restore(pool: PgPool) {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().canonicalize().unwrap().join("songs");
    std::fs::create_dir(&root).unwrap();
    silent_track(&root);
    let listener = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,'listener','Listener')")
        .bind(listener).execute(&pool).await.unwrap();
    let access = PostgresContentAccessRepository::new(pool.clone());
    let repo = PostgresCatalogRepository::new(pool.clone()).with_features(
        CatalogFeatures {
            music: true,
            ..Default::default()
        },
    );
    let library = repo
        .register(
            &access.resolve_corpus(listener).await.unwrap(),
            root.parent().unwrap(),
            &RegisterLibrary {
                name: "Music".into(),
                family: LibraryFamily::Music,
                roots: vec!["songs".into()],
                watch_for_changes: false,
            },
        )
        .await
        .unwrap()
        .id;
    let corpus = access.resolve_corpus(listener).await.unwrap();
    let source = repo.scan_source(&corpus, library).await.unwrap();
    let local = scanner(&repo, None);
    assert_eq!(local.full(&source).await.unwrap().published, 1);
    assert_eq!(count(&pool).await, 0);
    sqlx::query(
        "UPDATE catalog_assets SET probe_notes=probe_notes-'exact_release'",
    )
    .execute(&pool)
    .await
    .unwrap();

    let offline = Arc::new(Fixture {
        offline: true,
        ..Default::default()
    });
    let outage = scanner(&repo, Some(offline.clone()));
    outage.full(&source).await.unwrap();
    assert_eq!(offline.urls.lock().await.len(), 1);
    let retry: bool =
        sqlx::query_scalar("SELECT retry_at>now() FROM catalog_music_fronts")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(retry);
    let fixture = Arc::new(Fixture {
        redirect: true,
        ..Default::default()
    });
    let scan = scanner(&repo, Some(fixture.clone()));
    scan.full(&source).await.unwrap();
    assert!(fixture.urls.lock().await.is_empty());
    sqlx::query("UPDATE catalog_music_fronts SET retry_at=now()")
        .execute(&pool)
        .await
        .unwrap();
    let start = Instant::now();
    scan.full(&source).await.unwrap();
    assert!(start.elapsed() >= Duration::from_secs(1));
    assert_eq!(
        fixture.urls.lock().await.as_slice(),
        [
            format!("https://coverartarchive.org/release/{RELEASE}/front-500"),
            format!(
                "https://archive.org/download/mbid-{RELEASE}/mbid-{RELEASE}-123-500.jpg"
            ),
            format!(
                "https://dn710604.ca.archive.org/0/items/mbid-{RELEASE}/mbid-{RELEASE}-123_thumb500.jpg"
            )
        ]
    );
    let (id, revision, origin) = published(&pool).await;
    assert_eq!(origin, "musicbrainz:front");
    assert_eq!(count(&pool).await, 3);
    let request = ArtworkRequest {
        target: ItemRef {
            library,
            item: ItemId(id),
        },
        slot: ArtSlot::Cover,
        revision,
    };
    assert!(
        repo.artwork(&corpus, &request)
            .await
            .unwrap()
            .starts_with(&[0xff, 0xd8])
    );
    scan.full(&source).await.unwrap();
    assert_eq!(published(&pool).await.1, revision);

    let sidecar = root.join("cover.jpg");
    std::fs::write(&sidecar, jpeg(36)).unwrap();
    scan.changed(&source, std::slice::from_ref(&sidecar))
        .await
        .unwrap();
    assert_eq!(published(&pool).await.2, "local:member");
    assert!(repo.artwork(&corpus, &request).await.is_err());
    sqlx::query("UPDATE catalog_artwork SET pinned=true,provenance='manual' WHERE item_id=$1").bind(id).execute(&pool).await.unwrap();
    std::fs::remove_file(&sidecar).unwrap();
    scan.changed(&source, &[sidecar]).await.unwrap();
    let pinned: bool = sqlx::query_scalar(
        "SELECT pinned FROM catalog_artwork WHERE item_id=$1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(pinned);
    sqlx::query("DELETE FROM catalog_artwork WHERE item_id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("SELECT ferrex.catalog_refresh_music_cover($1,$2,false)")
        .bind(library.0)
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(count(&pool).await, 1); // Artist waits for its own summary.
    sqlx::query("SELECT ferrex.catalog_refresh_music_cover($1,$2,true)")
        .bind(library.0)
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    assert!(published(&pool).await.1 > revision);
    assert_eq!(published(&pool).await.2, "musicbrainz:front");
    scan.full(&source).await.unwrap();
    assert_eq!(count(&pool).await, 3);
    assert_eq!(fixture.urls.lock().await.len(), 3);
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1")
        .bind(listener).execute(&pool).await.unwrap();
    assert!(
        repo.artwork(
            &corpus,
            &ArtworkRequest {
                revision: published(&pool).await.1,
                ..request
            }
        )
        .await
        .is_err()
    );
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn archive_stop_conflicting_evidence_and_concurrent_pin(pool: PgPool) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    silent_track(&root);
    let source = CatalogSource {
        id: LibraryId::new(),
        family: LibraryFamily::Music,
        roots: vec![root.clone()],
        watch: false,
    };
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Local','music',ARRAY[$2])")
        .bind(source.id.0).bind(root.to_str().unwrap()).execute(&pool).await.unwrap();
    let repo = PostgresCatalogRepository::new(pool.clone());
    let fixture = Arc::new(Fixture {
        wait: true,
        ..Default::default()
    });
    let scan = scanner(&repo, Some(fixture.clone()));
    let control = WalkControl::default();
    let stop = async {
        fixture.entered.notified().await;
        assert!(control.change(ScanState::Stopped));
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(15), async {
        tokio::join!(scan.controlled(&source, &control), stop)
    })
    .await
    .unwrap();
    assert!(result.is_err());
    assert_eq!(count(&pool).await, 0);
    let id: Uuid = sqlx::query_scalar(
        "SELECT id FROM catalog_items WHERE kind='music.release'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let generation: i64 =
        sqlx::query_scalar("SELECT generation FROM catalog_scans")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        repo.missing_fronts(source.id, generation)
            .await
            .unwrap()
            .len(),
        1
    );
    sqlx::query("INSERT INTO catalog_aliases(library_id,item_id,provider,entity,external_id,provenance)
      VALUES ($1,$2,'musicbrainz','release',$3,'tags')").bind(source.id.0).bind(id).bind(Uuid::new_v4().to_string()).execute(&pool).await.unwrap();
    assert!(
        repo.missing_fronts(source.id, generation)
            .await
            .unwrap()
            .is_empty()
    );
    sqlx::query(
        "DELETE FROM catalog_aliases WHERE item_id=$1 AND external_id<>$2",
    )
    .bind(id)
    .bind(RELEASE)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE catalog_assets SET probe_notes=jsonb_set(probe_notes,'{exact_release}','false')").execute(&pool).await.unwrap();
    assert!(
        repo.missing_fronts(source.id, generation)
            .await
            .unwrap()
            .is_empty()
    );
    sqlx::query("UPDATE catalog_assets SET probe_notes=jsonb_set(probe_notes,'{exact_release}','true')").execute(&pool).await.unwrap();

    let edit = async {
        fixture.entered.notified().await;
        sqlx::query("INSERT INTO catalog_artwork(library_id,item_id,slot,revision,provenance,pinned,fingerprint,jpeg,width,height)
          VALUES($1,$2,'cover',1,'manual',true,'pin',$3,24,24)").bind(source.id.0).bind(id).bind(jpeg(24)).execute(&pool).await.unwrap();
        fixture.release.notify_one();
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(15), async {
        tokio::join!(scan.full(&source), edit)
    })
    .await
    .unwrap();
    result.unwrap();
    let rows: i64 =
        sqlx::query_scalar("SELECT count(*) FROM catalog_music_fronts")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(rows, 0);
    let pin: bool = sqlx::query_scalar(
        "SELECT pinned FROM catalog_artwork WHERE item_id=$1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(pin);
}

/// One inventory can produce more misses than a foreground lookup would
/// consider. The consumer resumes from publications without another walk.
#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn background_continues_after_one_inventory_and_reuses_the_cache(
    pool: PgPool,
) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    for n in 1..=26 {
        let album = format!("Album {n}");
        let dir = root.join(&album);
        std::fs::create_dir(&dir).unwrap();
        silent_release(&dir, &album, &Uuid::new_v4().to_string());
    }
    let source = CatalogSource {
        id: LibraryId::new(),
        family: LibraryFamily::Music,
        roots: vec![root.clone()],
        watch: false,
    };
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Collection','music',ARRAY[$2])")
        .bind(source.id.0).bind(root.to_str().unwrap()).execute(&pool).await.unwrap();
    let repo = PostgresCatalogRepository::new(pool.clone());
    let disabled = scanner(&repo, None);
    assert!(disabled.background_covers().is_none());
    let fixture = Arc::new(Fixture::default());
    let scan = scanner(&repo, Some(fixture.clone()));
    let mut worker = scan.background_covers().unwrap();
    assert!(scan.clone().background_covers().is_none());
    scan.full(&source).await.unwrap();
    assert!(fixture.urls.lock().await.is_empty());
    let (library, generation, head) = repo.cover_heads().await.unwrap()[0];
    let mut seen = std::collections::HashSet::new();
    let mut after = 0;
    while after < head {
        let (through, jobs) = repo
            .cover_batch(library, generation, after, head)
            .await
            .unwrap();
        assert!(through > after && through <= head && jobs.len() <= 8);
        for job in jobs {
            assert!(seen.insert(job.album));
        }
        after = through;
    }
    assert_eq!(seen.len(), 26);
    // Keep most of the collection in the existing miss cooldown to avoid
    // slowing these tests with a long series of real rate-limit waits.
    sqlx::query("INSERT INTO catalog_music_fronts(library_id,item_id,release_id,retry_at)
        SELECT library_id,album_id,release_id,now()+interval '1 day'
          FROM catalog_music_cover_candidates ORDER BY album_id OFFSET 1").execute(&pool).await.unwrap();
    sqlx::query("UPDATE libraries SET enabled=false WHERE id=$1")
        .bind(library.0)
        .execute(&pool)
        .await
        .unwrap();
    worker.step().await.unwrap();
    assert!(fixture.urls.lock().await.is_empty());
    sqlx::query("UPDATE libraries SET enabled=true WHERE id=$1")
        .bind(library.0)
        .execute(&pool)
        .await
        .unwrap();
    for _ in 0..6 {
        if worker.step().await.unwrap() >= Duration::from_secs(20) {
            break;
        }
    }
    assert_eq!(fixture.urls.lock().await.len(), 1);
    let _ = published(&pool).await;
    drop(worker);
    let mut worker = scan.background_covers().unwrap();
    for _ in 0..6 {
        if worker.step().await.unwrap() >= Duration::from_secs(20) {
            break;
        }
    }
    assert_eq!(fixture.urls.lock().await.len(), 1);
    // A later edition choice publishes a fresh album revision. No new
    // filesystem event is needed for the new evidence to be seen.
    let id:Uuid=sqlx::query_scalar("DELETE FROM catalog_music_fronts WHERE item_id=
        (SELECT item_id FROM catalog_music_fronts WHERE retry_at IS NOT NULL LIMIT 1) RETURNING item_id")
        .fetch_one(&pool).await.unwrap();
    sqlx::query("UPDATE catalog_items SET title=title WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    worker.step().await.unwrap();
    assert_eq!(fixture.urls.lock().await.len(), 2);
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM catalog_music_fronts WHERE picture IS NOT NULL").fetch_one(&pool).await.unwrap(),2);
}
