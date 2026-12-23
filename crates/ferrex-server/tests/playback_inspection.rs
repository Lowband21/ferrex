//! What the server knows about a video file, whether a viewer or the
//! background worker asked first.

use ferrex_core::database::repositories::media_inspections::MediaInspections;
use ferrex_server::infra::playback::inspector::{
    Inspector, InspectorError, spawn,
};
use ferrex_transcode::tools::Tools;
use sqlx::PgPool;
use std::{path::Path, process::Command, sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

fn film(path: &Path, seconds: u32, format: &[&str]) {
    let source = format!("testsrc2=s=320x180:r=24:d={seconds}");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", &source])
        .args(["-c:v", "libx264", "-preset", "veryfast", "-g", "48"])
        .args(format)
        .arg(path)
        .status()
        .unwrap();
    assert!(made.success());
}

async fn add_file(pool: &PgPool, library: Uuid, path: &Path) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO media_files (id, library_id, media_id, media_type, file_path, filename, file_size)
         VALUES ($1, $2, $3, 'movie', $4, $4, 1)",
    )
    .bind(id)
    .bind(library)
    .bind(Uuid::now_v7())
    .bind(path.to_str().unwrap())
    .execute(pool)
    .await
    .unwrap();
    id
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn viewers_and_the_background_share_what_was_found(pool: PgPool) {
    let films = tempfile::tempdir().unwrap();
    let library = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries (id, name, library_type, paths) VALUES ($1, 'Films', 'movies', ARRAY[$2])")
        .bind(library)
        .bind(films.path().to_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    let path = |name: &str| films.path().join(name);
    film(&path("indexed.mkv"), 6, &[]);
    film(&path("recording.ts"), 6, &["-f", "mpegts"]);
    std::fs::write(path("broken.mkv"), vec![7; 4096]).unwrap();
    let indexed = add_file(&pool, library, &path("indexed.mkv")).await;
    let recording = add_file(&pool, library, &path("recording.ts")).await;
    let broken = add_file(&pool, library, &path("broken.mkv")).await;
    let gone = add_file(&pool, library, &path("gone.mkv")).await;

    let store = MediaInspections::new(pool.clone());
    let inspector =
        Arc::new(Inspector::new(Tools::new("ffmpeg", "ffprobe"), pool));

    // A viewer gets an answer now, without the recording's keyframes, which
    // only reading all of it can find.
    let facts = inspector
        .facts(indexed, &path("indexed.mkv"))
        .await
        .unwrap();
    assert_eq!(facts.facts.main_video().unwrap().width, 320);
    assert_eq!(facts.keyframes.unwrap().points().len(), 3);
    assert!(store.get(indexed).await.unwrap().unwrap().complete);
    let facts = inspector
        .facts(recording, &path("recording.ts"))
        .await
        .unwrap();
    assert_eq!(facts.keyframes, None);
    assert!(!store.get(recording).await.unwrap().unwrap().complete);

    let stop = CancellationToken::new();
    let worker = spawn(Arc::clone(&inspector), stop.clone());
    let all_seen = async {
        loop {
            let progress = inspector.progress().await.unwrap();
            let recording = store.get(recording).await.unwrap().unwrap();
            if progress.failed == 2 && recording.complete {
                break progress;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let progress = tokio::time::timeout(Duration::from_secs(60), all_seen)
        .await
        .unwrap();
    assert_eq!((progress.files, progress.inspected), (4, 2));
    stop.cancel();
    worker.await.unwrap();
    let facts = inspector
        .facts(recording, &path("recording.ts"))
        .await
        .unwrap();
    assert_eq!(facts.keyframes.unwrap().points().len(), 3);

    // A damaged file is not opened again, a missing one is once it returns.
    assert!(matches!(
        inspector.facts(broken, &path("broken.mkv")).await,
        Err(InspectorError::KnownFailure(_))
    ));
    film(&path("gone.mkv"), 2, &[]);
    assert!(inspector.facts(gone, &path("gone.mkv")).await.is_ok());

    // Replacing a file replaces what is known about it.
    film(&path("indexed.mkv"), 10, &[]);
    let facts = inspector
        .facts(indexed, &path("indexed.mkv"))
        .await
        .unwrap();
    assert_eq!(facts.keyframes.unwrap().points().len(), 5);
}
