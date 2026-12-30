//! Cross-volume moves have no persistent file key. Keep earlier files
//! outside the roots during these tests so their inodes cannot be reused.
use super::*;
use ferrex_core::api::types::catalog::{
    AudioMove, MoveDecision, MoveReason, ReviewLocal, ReviewLocalRequest,
};

fn silent(root: &Path, name: &str) {
    generate(
        root,
        name,
        &[
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=44100:cl=mono:d=2",
            "-c:a",
            "flac",
            "-metadata",
            "title=Quiet",
            "-metadata",
            "album=First edition",
            "-metadata",
            "artist=Fixture",
            "-metadata",
            "track=3",
            "-metadata",
            "disc=1",
            "-metadata",
            "date=2009",
        ],
    );
}

fn moves(id: LibraryId) -> ReviewLocalRequest {
    ReviewLocalRequest {
        library: id.0,
        action: ReviewLocal::Moves {
            query: String::new(),
            after: None,
        },
    }
}

fn decide(
    id: LibraryId,
    record: &AudioMove,
    decision: MoveDecision,
) -> ReviewLocalRequest {
    ReviewLocalRequest {
        library: id.0,
        action: ReviewLocal::DecideMove {
            target: record.target.clone(),
            decision,
        },
    }
}

async fn stored(
    pool: &PgPool,
    id: LibraryId,
    path: &str,
) -> (Uuid, Uuid, String, i64) {
    sqlx::query_as("SELECT b.item_id,a.id,a.file_key,a.revision FROM catalog_assets a
        JOIN catalog_local_bindings b ON b.library_id=a.library_id AND b.asset_id=a.id
        WHERE a.library_id=$1 AND a.relative_path=$2 AND a.available")
        .bind(id.0).bind(path).fetch_one(pool).await.unwrap()
}

async fn binding_ids(pool: &PgPool, id: LibraryId, item: Uuid) -> Vec<Uuid> {
    sqlx::query_scalar("SELECT id FROM catalog_playlist_entries WHERE library_id=$1 AND item_id=$2 ORDER BY position")
        .bind(id.0).bind(item).fetch_all(pool).await.unwrap()
}

#[cfg(target_os = "linux")]
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_audio_moves_retain_only_matching_releases(pool: PgPool) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("disc");
    fs::create_dir(&root).unwrap();
    silent(&root, "One.flac");
    let list = root.join("Twice.m3u");
    fs::write(&list, "One.flac\nOne.flac\n").unwrap();
    let account = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,'listener','Listener')")
        .bind(account).execute(&pool).await.unwrap();
    let access = PostgresContentAccessRepository::new(pool.clone());
    let repo = PostgresCatalogRepository::new(pool.clone());
    let library = repo
        .register(
            &access.resolve_corpus(account).await.unwrap(),
            &base,
            &RegisterLibrary {
                name: "Records".into(),
                family: LibraryFamily::Music,
                roots: vec!["disc".into()],
                watch_for_changes: false,
            },
        )
        .await
        .unwrap()
        .id;
    let corpus = access.resolve_corpus(account).await.unwrap();
    let source = repo.scan_source(&corpus, library).await.unwrap();
    let scanner = CatalogScanner::new(
        repo.clone(),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );
    assert_eq!(scanner.full(&source).await.unwrap().published, 1);
    let (item, asset, key, revision) = stored(&pool, library, "One.flac").await;
    let target = repo
        .page(&corpus, &browse(library, "songs", ""))
        .await
        .unwrap()
        .entries[0]
        .target;
    assert_eq!(item, target.item.0);
    let entries = binding_ids(&pool, library, item).await;
    assert_eq!(entries.len(), 2);
    let grant = repo
        .open(
            &corpus,
            &OpenRequest {
                target,
                edition: None,
                rendition: None,
                presentation: Presentation::Audio,
                outputs: Outputs {
                    audio: true,
                    ..Default::default()
                },
            },
        )
        .await
        .unwrap()
        .lease
        .unwrap()
        .id;
    sqlx::query("INSERT INTO catalog_history(account_id,library_id,item_id,session_id,played_ms,counted_at)
        VALUES($1,$2,$3,$4,1700,now())").bind(account).bind(library.0).bind(item).bind(Uuid::new_v4())
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO catalog_viewers(account_id,library_id,item_id,favorite,plays)
        VALUES($1,$2,$3,true,1) ON CONFLICT(account_id,library_id,item_id) DO UPDATE SET favorite=true,plays=1")
        .bind(account).bind(library.0).bind(item).execute(&pool).await.unwrap();
    fs::copy(root.join("One.flac"), root.join("New.flac")).unwrap();
    fs::rename(root.join("One.flac"), base.join("first.flac")).unwrap();
    fs::write(&list, "New.flac\nNew.flac\n").unwrap();
    let automatic = scanner
        .changed(&source, &[root.join("New.flac")])
        .await
        .unwrap();
    assert_eq!(
        (
            automatic.inspected,
            automatic.awaiting_review,
            automatic.quarantined
        ),
        (1, 0, 0)
    );
    let (same, resource, new_key, new_revision) =
        stored(&pool, library, "New.flac").await;
    assert_eq!((same, resource), (item, asset));
    assert_ne!(key, new_key);
    assert!(new_revision > revision);
    assert_eq!(binding_ids(&pool, library, item).await, entries);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM catalog_leases WHERE id=$1"
        )
        .bind(grant)
        .fetch_one(&pool)
        .await
        .unwrap(),
        0
    );
    assert!(
        repo.review_local(&corpus, &moves(library))
            .await
            .unwrap()
            .moves
            .is_empty()
    );
    // Identical audio on a different edition needs a deliberate decision.
    generate(
        &root,
        "Other.flac",
        &[
            "-i",
            "New.flac",
            "-c:a",
            "copy",
            "-metadata",
            "album=Second edition",
        ],
    );
    fs::rename(root.join("New.flac"), base.join("second.flac")).unwrap();
    let held = scanner.full(&source).await.unwrap();
    assert_eq!((held.awaiting_review, held.quarantined), (1, 0));
    assert!(
        !repo
            .detail(&corpus, target)
            .await
            .unwrap()
            .summary
            .available
    );
    let request = moves(library);
    assert!(
        repo.clone()
            .with_features(Default::default())
            .review_local(&corpus, &request)
            .await
            .is_err()
    );
    let response = repo.review_local(&corpus, &request).await.unwrap();
    assert!(response.has_moves);
    assert_eq!(response.moves.len(), 1);
    let pending = &response.moves[0];
    assert!(pending.preview.incoming.contains("Second edition"));
    assert!(!pending.preview.incoming.contains(root.to_str().unwrap()));
    assert!(
        !serde_json::to_string(&response)
            .unwrap()
            .contains("frames-1:")
    );
    assert_eq!(pending.preview.reason, MoveReason::Release);
    assert_eq!(pending.preview.earlier.len(), 1);
    use ferrex_core::database::repositories::reviews::{Reader, Reviews};
    let desk = Reviews::new(pool.clone());
    let editor = Reader {
        account,
        library: None,
    };
    assert_eq!(
        desk.recording_moves(editor).await.unwrap(),
        [(library.0, "Records".to_owned(), 1)]
    );
    assert!(
        desk.recording_moves(Reader {
            account,
            library: Some(Uuid::new_v4())
        })
        .await
        .unwrap()
        .is_empty()
    );
    let other = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,'other','Other')")
        .bind(other).execute(&pool).await.unwrap();
    let revoked = access.resolve_corpus(other).await.unwrap();
    sqlx::query("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1")
        .bind(other).execute(&pool).await.unwrap();
    assert!(
        desk.recording_moves(Reader {
            account: other,
            library: None
        })
        .await
        .unwrap()
        .is_empty()
    );
    assert!(repo.review_local(&revoked, &request).await.is_err());
    assert!(
        repo.review_local(
            &revoked,
            &decide(library, pending, MoveDecision::Retain(item))
        )
        .await
        .is_err()
    );
    assert!(
        repo.review_local(
            &access.resolve_corpus(other).await.unwrap(),
            &request
        )
        .await
        .is_err()
    );
    assert_eq!(pending.preview.earlier[0].item, item);
    assert!(pending.preview.earlier[0].selectable);
    assert!(
        repo.review_local(
            &corpus,
            &decide(library, pending, MoveDecision::Retain(Uuid::new_v4()))
        )
        .await
        .is_err()
    );
    let confirm = decide(library, pending, MoveDecision::Retain(item));
    let saved = repo.review_local(&corpus, &confirm).await.unwrap();
    assert!(saved.applied);
    assert!(repo.review_local(&corpus, &confirm).await.is_err());
    assert!(
        !repo
            .detail(&corpus, target)
            .await
            .unwrap()
            .summary
            .available
    );
    // No choice can outlive a new file even when the sound is unchanged.
    generate(
        &root,
        "Fresh.flac",
        &[
            "-i",
            "Other.flac",
            "-c:a",
            "copy",
            "-metadata",
            "album=Third edition",
        ],
    );
    fs::rename(root.join("Other.flac"), base.join("third.flac")).unwrap();
    fs::rename(root.join("Fresh.flac"), root.join("Other.flac")).unwrap();
    assert_eq!(scanner.full(&source).await.unwrap().awaiting_review, 1);
    let current = repo
        .review_local(&corpus, &request)
        .await
        .unwrap()
        .moves
        .remove(0);
    assert_eq!(current.target.id, pending.target.id);
    assert!(current.target.revision > saved.moves[0].target.revision);
    assert!(current.decision.is_none());
    assert!(
        !repo
            .detail(&corpus, target)
            .await
            .unwrap()
            .summary
            .available
    );
    let separate = decide(library, &current, MoveDecision::Separate);
    let separate = repo.review_local(&corpus, &separate).await.unwrap();
    let withdraw = decide(library, &separate.moves[0], MoveDecision::Clear);
    repo.review_local(&corpus, &withdraw).await.unwrap();
    assert_eq!(scanner.full(&source).await.unwrap().awaiting_review, 1);
    let current = repo
        .review_local(&corpus, &request)
        .await
        .unwrap()
        .moves
        .remove(0);
    let keep = decide(library, &current, MoveDecision::Retain(item));
    repo.review_local(&corpus, &keep).await.unwrap();
    fs::write(&list, "Other.flac\nOther.flac\n").unwrap();
    assert_eq!(scanner.full(&source).await.unwrap().awaiting_review, 0);
    assert!(repo.review_local(&corpus, &keep).await.is_err());
    let (same, resource, _, _) = stored(&pool, library, "Other.flac").await;
    assert_eq!((same, resource), (item, asset));
    assert_eq!(binding_ids(&pool, library, item).await, entries);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT played_ms FROM catalog_history WHERE item_id=$1"
        )
        .bind(item)
        .fetch_one(&pool)
        .await
        .unwrap(),
        1700
    );
    let viewer = repo
        .detail(&corpus, target)
        .await
        .unwrap()
        .media
        .unwrap()
        .viewer
        .unwrap();
    assert!(viewer.favorite);
    assert_eq!(viewer.plays, 1);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM catalog_asset_locations WHERE asset_id=$1"
        )
        .bind(asset)
        .fetch_one(&pool)
        .await
        .unwrap(),
        2
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM catalog_audio_arrivals"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        0
    );
    assert_eq!(scanner.full(&source).await.unwrap().unchanged, 1);
}

#[cfg(target_os = "linux")]
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_audio_moves_wait_for_all_paths_and_never_absorb_copies(
    pool: PgPool,
) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let first = base.join("first");
    let last = base.join("last");
    fs::create_dir_all(first.join("deep")).unwrap();
    fs::create_dir(&last).unwrap();
    silent(&first, "deep/One.flac");
    let owner = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,'editor','Editor')")
        .bind(owner).execute(&pool).await.unwrap();
    let access = PostgresContentAccessRepository::new(pool.clone());
    let repo = PostgresCatalogRepository::new(pool.clone());
    let library = repo
        .register(
            &access.resolve_corpus(owner).await.unwrap(),
            &base,
            &RegisterLibrary {
                name: "Records".into(),
                family: LibraryFamily::Music,
                roots: vec!["first".into(), "last".into()],
                watch_for_changes: false,
            },
        )
        .await
        .unwrap()
        .id;
    let corpus = access.resolve_corpus(owner).await.unwrap();
    let source = repo.scan_source(&corpus, library).await.unwrap();
    let scanner = CatalogScanner::new(
        repo.clone(),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );
    let request = moves(library);
    scanner.full(&source).await.unwrap();
    let (item, asset, _, _) = stored(&pool, library, "deep/One.flac").await;
    let old = first.join("deep/One.flac");
    let parked = base.join("parked.flac");
    let new = last.join("New.flac");
    // The old share looks empty. Do not take its history or permit an
    // approval until a complete scan can tell whether both files exist.
    fs::copy(&old, &new).unwrap();
    fs::rename(&old, &parked).unwrap();
    let report = scanner.full(&source).await.unwrap();
    assert_eq!(report.awaiting_review, 1);
    assert_eq!(report.unavailable, 0);
    let page = repo.review_local(&corpus, &request).await.unwrap();
    let row = &page.moves[0];
    assert_eq!(row.preview.reason, MoveReason::Unavailable);
    assert!(!row.preview.earlier[0].selectable);
    assert!(
        repo.review_local(
            &corpus,
            &decide(library, row, MoveDecision::Retain(item))
        )
        .await
        .is_err()
    );
    // The old name is discovered after the new file, in a deeper folder.
    fs::rename(&parked, &old).unwrap();
    let report = scanner.full(&source).await.unwrap();
    assert_eq!(report.awaiting_review, 0);
    let (copy, _, _, _) = stored(&pool, library, "New.flac").await;
    assert_ne!(item, copy);
    assert_eq!(stored(&pool, library, "deep/One.flac").await.1, asset);
    assert!(
        !repo
            .review_local(&corpus, &request)
            .await
            .unwrap()
            .has_moves
    );
    // Two replacements in different folders and two missing originals.
    // The first file encountered must not win by enumeration order.
    let a = first.join("Near.flac");
    let b = last.join("Far.flac");
    fs::copy(&new, &a).unwrap();
    fs::copy(&new, &b).unwrap();
    fs::rename(&new, base.join("stored.flac")).unwrap();
    fs::rename(&old, &parked).unwrap();
    let report = scanner.full(&source).await.unwrap();
    assert_eq!((report.awaiting_review, report.unavailable), (2, 2));
    let page = repo.review_local(&corpus, &request).await.unwrap();
    assert_eq!(page.moves.len(), 2);
    for arrival in &page.moves {
        assert_eq!(arrival.preview.reason, MoveReason::Several);
        assert_eq!(arrival.preview.earlier.len(), 2);
        assert!(arrival.preview.earlier.iter().all(|r| r.selectable));
    }
    let near = page
        .moves
        .iter()
        .find(|m| m.preview.incoming.contains("Near.flac"))
        .unwrap();
    let far = page
        .moves
        .iter()
        .find(|m| m.preview.incoming.contains("Far.flac"))
        .unwrap();
    let query = ReviewLocalRequest {
        library: library.0,
        action: ReviewLocal::Moves {
            query: "near".into(),
            after: None,
        },
    };
    assert_eq!(
        repo.review_local(&corpus, &query).await.unwrap().moves,
        [near.clone()]
    );
    let keep = decide(library, near, MoveDecision::Retain(item));
    let split = decide(library, far, MoveDecision::Separate);
    repo.review_local(&corpus, &keep).await.unwrap();
    repo.review_local(&corpus, &split).await.unwrap();
    // A sibling's completed decision may narrow the other evidence.
    // Confirm it once more if the missing set changed during the scan.
    scanner.full(&source).await.unwrap();
    let rest = repo.review_local(&corpus, &request).await.unwrap();
    for row in &rest.moves {
        assert!(row.preview.incoming.contains("Far.flac"));
        assert!(row.decision.is_none());
        repo.review_local(
            &corpus,
            &decide(library, row, MoveDecision::Separate),
        )
        .await
        .unwrap();
    }
    assert_eq!(scanner.full(&source).await.unwrap().awaiting_review, 0);
    assert_eq!(stored(&pool, library, "Near.flac").await.1, asset);
    let separate = stored(&pool, library, "Far.flac").await.0;
    assert_ne!(separate, item);
    assert_ne!(separate, copy);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM catalog_audio_arrivals"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        0
    );
}

#[cfg(target_os = "linux")]
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_audio_moves_never_follow_file_ids_into_retired_roots(
    pool: PgPool,
) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let old = base.join("source");
    let new = base.join("destination");
    fs::create_dir(&old).unwrap();
    fs::create_dir(&new).unwrap();
    silent(&old, "Earlier.flac");
    let owner = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,'editor','Editor')")
        .bind(owner).execute(&pool).await.unwrap();
    let access = PostgresContentAccessRepository::new(pool.clone());
    let repo = PostgresCatalogRepository::new(pool.clone());
    let library = repo
        .register(
            &access.resolve_corpus(owner).await.unwrap(),
            &base,
            &RegisterLibrary {
                name: "Records".into(),
                family: LibraryFamily::Music,
                roots: vec!["source".into()],
                watch_for_changes: false,
            },
        )
        .await
        .unwrap()
        .id;
    let corpus = access.resolve_corpus(owner).await.unwrap();
    let source = repo.scan_source(&corpus, library).await.unwrap();
    let scanner = CatalogScanner::new(
        repo.clone(),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );
    scanner.full(&source).await.unwrap();
    let (item, asset, file_key, _) =
        stored(&pool, library, "Earlier.flac").await;

    // This is the same filesystem. The old folder is reachable but no
    // longer included. The scanner may only inspect the new folder.
    fs::rename(old.join("Earlier.flac"), new.join("Now.flac")).unwrap();
    sqlx::query("UPDATE libraries SET paths=ARRAY[$2::text] WHERE id=$1")
        .bind(library.0)
        .bind(new.to_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    let corpus = access.resolve_corpus(owner).await.unwrap();
    let source = repo.scan_source(&corpus, library).await.unwrap();
    let report = scanner.full(&source).await.unwrap();
    assert_eq!(report.awaiting_review, 1);
    let waiting = repo.review_local(&corpus, &moves(library)).await.unwrap();
    let pending = &waiting.moves[0];
    assert_eq!(pending.preview.reason, MoveReason::Unavailable);
    assert!(pending.preview.earlier[0].selectable);
    assert_eq!(pending.preview.earlier[0].item, item);
    repo.review_local(
        &corpus,
        &decide(library, pending, MoveDecision::Retain(item)),
    )
    .await
    .unwrap();
    assert_eq!(scanner.full(&source).await.unwrap().awaiting_review, 0);
    let (kept, location, after, _) = stored(&pool, library, "Now.flac").await;
    assert_eq!((kept, location, after), (item, asset, file_key));
}
