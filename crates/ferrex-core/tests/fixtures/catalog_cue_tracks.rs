use super::*;
use ferrex_core::api::types::catalog::PlaylistAction;
use ferrex_core::database::repositories::catalog::MusicIndexQuery;

const SHEET: &str = r#"TITLE "Frames"
PERFORMER "Lab"
FILE "disc.flac" WAVE
 TRACK 01 AUDIO
   TITLE "Calibration"
   INDEX 01 00:00:00
 TRACK 02 AUDIO
   TITLE "Second interval"
   PERFORMER "Meters"
   INDEX 00 00:00:67
   INDEX 01 00:01:01
 TRACK 03 AUDIO
   TITLE "Final interval"
   INDEX 01 00:02:00
"#;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_cue_disc_is_a_single_verified_source_and_independent_tracks(
    pool: PgPool,
) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("songs");
    fs::create_dir_all(&root).unwrap();
    generate(
        &root,
        "disc.flac",
        &[
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=44100:cl=mono:d=3",
            "-c:a",
            "flac",
            "-metadata",
            "title=Original image",
            "-metadata",
            "album=Frames",
        ],
    );
    let cue = root.join("disc.cue");
    fs::write(&cue, SHEET).unwrap();
    fs::write(root.join("disc.lrc"),
        "[offset:100]\n[00:00.20]pulse\n[00:01.25]<00:01.25>marker\n[00:02.10]end\n"
    ).unwrap();
    fs::write(root.join("disc.fr.lrc"), "[00:01.45]deux\n").unwrap();
    fs::write(root.join("disc.flac.ja-Latn.lrc"), "[00:01.50]ni\n").unwrap();
    fs::write(root.join("Rotation.m3u8"), "disc.flac\ndisc.flac\n").unwrap();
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
            &base,
            &RegisterLibrary {
                name: "Songs".into(),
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
    let scan = CatalogScanner::new(
        repo.clone(),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );
    let report = scan.full(&source).await.unwrap();
    assert_eq!((report.published, report.quarantined), (1, 0));
    let album = repo
        .page(&corpus, &browse(library, "library", ""))
        .await
        .unwrap();
    assert_eq!(album.entries.len(), 1);
    let album = album.entries[0].target;
    let order = ordered(album, "album");
    let tracks = repo.children(&corpus, &order).await.unwrap().titles;
    assert_eq!(
        tracks.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(),
        ["Calibration", "Second interval", "Final interval"]
    );
    let target = tracks[1].target;
    let names = repo
        .page(&corpus, &browse(library, "songs", "Meters"))
        .await
        .unwrap();
    assert_eq!(
        names.entries.iter().map(|t| t.target).collect::<Vec<_>>(),
        [target]
    );
    let media = repo.detail(&corpus, target).await.unwrap().media.unwrap();
    let tags = media.music.unwrap();
    assert_eq!(tags.track, Some(2));
    assert_eq!(tags.duration_ms, Some(987));
    assert!(tags.cue_tracks.is_empty());
    let lyrics = media.lyrics.unwrap();
    assert_eq!(lyrics.lines.len(), 1);
    assert_eq!(lyrics.seek_to(0, 0), Some(137));
    assert_eq!(lyrics.lines[0].words[0].at_ms, 137);
    let sheets = repo
        .music_lyrics(&corpus, library, target.item.0)
        .await
        .unwrap();
    assert_eq!(
        sheets
            .iter()
            .map(|s| s.language.as_str())
            .collect::<Vec<_>>(),
        ["und", "ja-Latn", "fr"]
    );
    assert_eq!(sheets[1].sheet.seek_to(0, 0), Some(487));
    assert_eq!(sheets[2].sheet.seek_to(0, 0), Some(437));
    assert_eq!(
        repo.music_lyrics(&corpus, library, tracks[2].target.item.0)
            .await
            .unwrap()
            .len(),
        1
    );
    let index = repo
        .music_rows(
            &corpus,
            library,
            ItemKind::Recording,
            &MusicIndexQuery {
                count: 8,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(index.len(), 3);
    assert_eq!(
        index
            .iter()
            .find(|row| row.id == target.item.0)
            .unwrap()
            .duration_ms,
        Some(987)
    );
    assert!(index.iter().all(|row| row.byte_len.is_none()
        && row.media_type.as_deref() == Some("audio/flac")));
    let list = repo
        .playlists(&corpus, library, &PlaylistAction::Index { after: None })
        .await
        .unwrap()
        .lists
        .remove(0);
    let entries = repo
        .playlists(
            &corpus,
            library,
            &PlaylistAction::Read {
                list: list.key,
                cursor: None,
            },
        )
        .await
        .unwrap()
        .entries;
    assert_eq!(entries.len(), 6);
    for (i, row) in entries.iter().enumerate() {
        assert_eq!(row.title.target, tracks[i % 3].target);
    }
    let request = OpenRequest {
        target,
        edition: None,
        rendition: None,
        presentation: Presentation::Audio,
        outputs: Outputs {
            audio: true,
            ..Default::default()
        },
    };
    let plan = repo.open(&corpus, &request).await.unwrap();
    let part = &plan.manifest.parts[0];
    let resource = ResourceRequest {
        lease_id: plan.lease.unwrap().id,
        target,
        edition: plan.manifest.edition,
        rendition: plan.manifest.rendition,
        part: part.id,
        manifest_revision: plan.manifest.revision,
        asset_revision: part.asset_revision,
    };
    let part = repo
        .resource(&corpus, &resource)
        .await
        .unwrap()
        .cue
        .unwrap();
    assert_eq!(part.first, 76 * 588);
    assert_eq!(part.after, Some(88200));
    sqlx::query("INSERT INTO catalog_viewers(account_id,library_id,item_id,favorite,plays) VALUES($1,$2,$3,true,3)
        ON CONFLICT (account_id,library_id,item_id) DO UPDATE SET favorite=true,plays=3")
        .bind(listener).bind(library.0).bind(target.item.0).execute(&pool).await.unwrap();
    let added = root.join("disc.de.lrc");
    fs::write(&added, "[00:01.45]zwei\n").unwrap();
    scan.changed(&source, &[added, root.join("Rotation.m3u8")])
        .await
        .unwrap();
    assert!(
        repo.music_lyrics(&corpus, library, target.item.0)
            .await
            .unwrap()
            .iter()
            .any(|s| s.language == "de")
    );
    let renamed = SHEET.replace("Second interval", "Relabelled");
    fs::write(&cue, &renamed).unwrap();
    scan.changed(&source, std::slice::from_ref(&cue))
        .await
        .unwrap();
    let changed = repo.detail(&corpus, target).await.unwrap();
    assert_eq!(changed.summary.title, "Relabelled");
    assert_eq!(changed.media.unwrap().viewer.unwrap().plays, 3);
    assert_eq!(
        repo.resource(&corpus, &resource).await.unwrap().cue,
        Some(part)
    );
    fs::write(&cue, renamed.replace("00:01:01", "00:01:02")).unwrap();
    scan.changed(&source, std::slice::from_ref(&cue))
        .await
        .unwrap();
    assert!(repo.resource(&corpus, &resource).await.is_err());
    assert!(repo.detail(&corpus, target).await.is_err());
    let recut = repo.children(&corpus, &order).await.unwrap().titles;
    assert_ne!(recut[0].target, tracks[0].target);
    assert_ne!(recut[1].target, target);
    assert_eq!(recut[2].target, tracks[2].target);
    assert!(
        repo.detail(&corpus, recut[1].target)
            .await
            .unwrap()
            .media
            .unwrap()
            .viewer
            .is_none_or(|v| !v.favorite && v.plays == 0)
    );
    let list = repo
        .playlists(&corpus, library, &PlaylistAction::Index { after: None })
        .await
        .unwrap()
        .lists
        .remove(0);
    let refreshed = repo
        .playlists(
            &corpus,
            library,
            &PlaylistAction::Read {
                list: list.key,
                cursor: None,
            },
        )
        .await
        .unwrap()
        .entries;
    assert_eq!(refreshed.len(), 6);
    for (i, row) in refreshed.iter().enumerate() {
        assert_eq!(row.title.target, recut[i % 3].target);
        assert_eq!(row.id == entries[i].id, i % 3 == 2);
    }
    fs::remove_file(&cue).unwrap();
    scan.changed(&source, std::slice::from_ref(&cue))
        .await
        .unwrap();
    let joined = repo
        .page(&corpus, &browse(library, "songs", ""))
        .await
        .unwrap()
        .entries;
    assert_eq!(joined.len(), 1);
    assert_eq!(joined[0].title, "Original image");
    let list = repo
        .playlists(&corpus, library, &PlaylistAction::Index { after: None })
        .await
        .unwrap()
        .lists
        .remove(0);
    let compact = repo
        .playlists(
            &corpus,
            library,
            &PlaylistAction::Read {
                list: list.key,
                cursor: None,
            },
        )
        .await
        .unwrap()
        .entries;
    assert_eq!(compact.len(), 2);
    assert!(
        compact
            .iter()
            .all(|entry| entry.title.target == joined[0].target)
    );
    fs::write(&cue, SHEET).unwrap();
    scan.changed(&source, std::slice::from_ref(&cue))
        .await
        .unwrap();
    let restored = repo
        .detail(&corpus, target)
        .await
        .unwrap()
        .media
        .unwrap()
        .viewer
        .unwrap();
    assert!(restored.favorite);
    assert_eq!(restored.plays, 3);
    assert!(repo.resource(&corpus, &resource).await.is_err());
    assert_eq!(scan.full(&source).await.unwrap().published, 0);

    // A missing list requires a complete inventory so that grace and
    // withdrawal match a manual rescan, even in a sidecar event batch.
    let deleted = root.join("Rotation.m3u8");
    fs::remove_file(&deleted).unwrap();
    scan.changed(&source, &[deleted, cue]).await.unwrap();
    assert!(
        repo.playlists(
            &corpus,
            library,
            &PlaylistAction::Index { after: None }
        )
        .await
        .unwrap()
        .lists
        .is_empty()
    );
}
