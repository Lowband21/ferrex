//! A second scheduler can take over while an old probe or walk is in
//! flight. Only the current generation may publish or declare files missing.
use super::*;
use crate::domain::scan::{
    actors::folder::ScannerFileFilterPolicy,
    catalog::{MediaTools, list_folder},
};

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn stale_probe_and_stale_sweep_cannot_publish(pool: PgPool) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap();
    let source = CatalogSource {
        id: LibraryId::new(),
        family: LibraryFamily::Music,
        roots: vec![path.clone()],
        watch: false,
    };
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Local','music',ARRAY[$2])")
        .bind(source.id.0).bind(path.to_str().unwrap()).execute(&pool).await.unwrap();
    std::fs::write(path.join("Song.flac"), b"observed").unwrap();
    let candidate = list_folder(
        &path,
        Path::new(""),
        source.family,
        &ScannerFileFilterPolicy::default(),
    )
    .await
    .unwrap()
    .candidates
    .pop()
    .unwrap();
    let result = candidate
        .resolve(
            &MediaTools::default(),
            Some(StreamFacts {
                content: Content::Audio,
                media_type: "audio/flac".into(),
                duration_ms: None,
                audio_codec: Some("flac".into()),
                video_codec: None,
                title: None,
                artist: None,
                album: None,
                attached_picture: None,
                notes: Default::default(),
            }),
        )
        .await
        .unwrap();
    let repo = PostgresCatalogRepository::new(pool.clone());
    let first = repo.start_inventory(&source).await.unwrap();
    let second = repo.start_inventory(&source).await.unwrap();
    let mut report = ScanReport::default();
    assert!(matches!(
        repo.admit(
            &first,
            Inspected {
                previous: None,
                result,
                changed: false,
            },
            &mut report,
            None
        )
        .await,
        Err(MediaError::Conflict(_))
    ));
    assert_eq!(report, ScanReport::default());
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_items")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    sqlx::query("INSERT INTO catalog_assets(library_id,root_path,relative_path,byte_len,modified_ns,
        content,seen_generation) VALUES($1,$2,'Old.flac',12,1,'audio',1)")
        .bind(source.id.0).bind(path.to_str().unwrap()).execute(&pool).await.unwrap();
    let current = repo.start_inventory(&source).await.unwrap();
    assert!(matches!(
        repo.complete_inventory(&second, true, Duration::ZERO, &mut report)
            .await,
        Err(MediaError::Conflict(_))
    ));
    // A targeted run cannot age out other files, even with zero grace.
    repo.complete_inventory(&current, false, Duration::ZERO, &mut report)
        .await
        .unwrap();
    let visible: bool = sqlx::query_scalar(
        "SELECT available AND missing_since IS NULL FROM catalog_assets",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(visible);
    assert!(
        repo.complete_inventory(&current, true, Duration::ZERO, &mut report)
            .await
            .is_err()
    );
}
