use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

fn tagged(root: &Path, name: &str, album: &str, embedded: bool) {
    let album = format!("album={album}");
    let mut args = vec!["-f", "lavfi", "-i", "sine=duration=0.4"];
    if embedded {
        args.extend([
            "-i",
            "source.png",
            "-map",
            "0:a",
            "-map",
            "1:v",
            "-c:v",
            "copy",
            "-disposition:v",
            "attached_pic",
            "-metadata:s:v",
            "comment=Cover (front)",
        ]);
    }
    args.extend([
        "-metadata",
        &album,
        "-metadata",
        "artist=Artist",
        "-metadata",
        "album_artist=Artist",
    ]);
    generate(root, name, &args);
}

#[tokio::test]
async fn local_cover_formats() {
    let encoders = Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .unwrap();
    let available = String::from_utf8_lossy(&encoders.stdout);
    for (file, encoder) in [
        ("A.flac", "flac"),
        ("A.m4a", "aac"),
        ("A.mp3", "libmp3lame"),
        ("A.opus", "libopus"),
        ("A.ogg", "libvorbis"),
    ] {
        if !available.contains(encoder) {
            continue;
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        cover(&root, "source.png", [90, 12, 50]);
        if matches!(file, "A.opus" | "A.ogg") {
            let image = fs::read(root.join("source.png")).unwrap();
            let mut data = vec![];
            data.extend(3_u32.to_be_bytes());
            data.extend(9_u32.to_be_bytes());
            data.extend(b"image/png");
            for value in [0, 100, 50, 24, 0, image.len() as u32] {
                data.extend(value.to_be_bytes());
            }
            data.extend(&image);
            let field =
                format!("METADATA_BLOCK_PICTURE={}", STANDARD.encode(&data));
            generate(
                &root,
                file,
                &[
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=duration=0.4",
                    "-c:a",
                    encoder,
                    "-metadata",
                    &field,
                ],
            );
        } else {
            tagged(&root, file, "Music", true);
        }
        fs::remove_file(root.join("source.png")).unwrap();
        fs::write(root.join("Folder.JPG"), b"bad").unwrap();
        let result = inspect(&root, LibraryFamily::Music).await;
        assert_eq!(result.streams.unwrap().content, Content::Audio, "{file}");
        let item = result.item.unwrap();
        let Selection::Selected(pic) = &item.artwork[0].selection else {
            panic!("{file}")
        };
        assert!(
            pic.provenance.starts_with("embedded:tag:"),
            "{file}: {}",
            pic.provenance
        );
        assert_eq!((pic.width, pic.height), (100, 50));
        assert!(pic.jpeg.starts_with(&[0xff, 0xd8]));
        eprintln!("verified {file} via {}", pic.provenance);
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn repair_and_inherit_only_within_the_release(pool: PgPool) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("songs");
    let first = root.join("Issue/CD 01 - Main");
    let second = root.join("Issue/Disc 2 of 2");
    let adjacent = root.join("Other edition");
    for path in [&first, &second, &adjacent] {
        fs::create_dir_all(path).unwrap();
    }
    cover(&first, "source.png", [200, 10, 30]);
    tagged(&first, "One.flac", "Album", true);
    fs::remove_file(first.join("source.png")).unwrap();
    tagged(&second, "Two.flac", "Album", false);
    tagged(&adjacent, "Three.flac", "Album", false);
    cover(&root, "Cover.jpg", [0, 200, 0]);
    cover(&adjacent, "back.png", [0, 200, 0]);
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
    let scanner = |tools| {
        CatalogScanner::new(
            repo.clone(),
            ScannerFileFilterPolicy::default(),
            tools,
            Duration::ZERO,
        )
    };
    assert_eq!(
        scanner(MediaTools::default())
            .full(&source)
            .await
            .unwrap()
            .published,
        3
    );
    let proofs = || {
        sqlx::query_as::<_,(Uuid,i64,String)>("SELECT id,revision,probe_notes->>'audio_digest' FROM catalog_assets ORDER BY id").fetch_all(&pool)
    };
    let original = proofs().await.unwrap();
    // Simulate an earlier scanner which did not find the APIC/PICTURE.
    sqlx::query("UPDATE catalog_assets SET attached_picture=NULL,probe_notes=probe_notes-'embedded_cover'")
        .execute(&pool).await.unwrap();
    sqlx::query("DELETE FROM catalog_artwork")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE catalog_scans SET covers_queued=false")
        .execute(&pool)
        .await
        .unwrap();
    let scan = scanner(MediaTools {
        ffprobe: root.join("no-probe"),
        ffmpeg: root.join("no-verify"),
    });
    let repaired = scan.full(&source).await.unwrap();
    assert_eq!((repaired.inspected, repaired.quarantined), (3, 0));
    assert_eq!(original, proofs().await.unwrap());
    let mut requests = Vec::new();
    for (view, count, covered) in
        [("artists", 1, 1), ("albums", 2, 1), ("songs", 3, 2)]
    {
        let page = repo
            .page(&corpus, &browse(library, view, ""))
            .await
            .unwrap();
        assert_eq!(page.entries.len(), count, "{view}");
        assert_eq!(
            page.entries
                .iter()
                .filter(|v| v.cover_revision.is_some())
                .count(),
            covered,
            "{view}"
        );
        for entry in page.entries {
            if view == "songs" {
                assert_eq!(
                    entry.cover_revision.is_some(),
                    entry.title != "Three"
                );
            }
            let Some(revision) = entry.cover_revision else {
                continue;
            };
            let request = ArtworkRequest {
                target: entry.target,
                slot: ArtworkSlot::Cover,
                revision,
            };
            let detail = repo.detail(&corpus, entry.target).await.unwrap();
            assert_eq!(detail.artwork[0].revision, revision);
            assert_eq!(entry, detail.summary);
            assert!(
                request
                    .path()
                    .ends_with(&format!("/artwork/cover/{revision}"))
            );
            let bytes = repo.artwork(&corpus, &request).await.unwrap();
            let pixel = image::load_from_memory(&bytes).unwrap().to_rgb8();
            assert!(pixel.get_pixel(0, 0)[0] > 180);
            let disabled = PostgresCatalogRepository::new(pool.clone())
                .with_features(Default::default());
            assert!(disabled.artwork(&corpus, &request).await.is_err());
            requests.push(request);
        }
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM catalog_pictures")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    assert_eq!(scan.full(&source).await.unwrap().unchanged, 3);
    for request in &requests {
        assert!(repo.artwork(&corpus, request).await.is_ok());
    }

    // Change only the source track. The album, other disc and artist must
    // receive fresh revisions without probing or walking adjacent albums.
    cover(&first, "One.flac-COVER.PNG", [0, 10, 220]);
    let path = first.join("One.flac-COVER.PNG");
    assert_eq!(
        scan.changed(&source, std::slice::from_ref(&path))
            .await
            .unwrap()
            .inspected,
        1
    );
    for request in &requests {
        assert!(repo.artwork(&corpus, request).await.is_err());
        let item = repo.detail(&corpus, request.target).await.unwrap();
        let bytes = repo
            .artwork(
                &corpus,
                &ArtworkRequest {
                    revision: item.summary.cover_revision.unwrap(),
                    ..request.clone()
                },
            )
            .await
            .unwrap();
        assert!(
            image::load_from_memory(&bytes)
                .unwrap()
                .to_rgb8()
                .get_pixel(0, 0)[2]
                > 190
        );
    }
    fs::remove_file(&path).unwrap();
    assert_eq!(scan.changed(&source, &[path]).await.unwrap().inspected, 1);
    assert_eq!(original, proofs().await.unwrap());

    let folder = root.join("Issue/Scans");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("Cover.jpg"), b"invalid").unwrap();
    cover(&folder, "01 - Front.JpEg", [20, 200, 30]);
    let event = folder.join("01 - Front.JpEg");
    assert_eq!(scan.changed(&source, &[event]).await.unwrap().inspected, 2);
    let provenance:String=sqlx::query_scalar("SELECT a.provenance FROM catalog_artwork a JOIN catalog_items i ON i.library_id=a.library_id AND i.id=a.item_id WHERE i.title='Two'").fetch_one(&pool).await.unwrap();
    assert_eq!(provenance, "Issue/Scans/01 - Front.JpEg");

    // An album with only a named sidecar loses that picture everywhere
    // after deletion. A previously inherited copy must not feed it back.
    let named = adjacent.join("Artist - Album (Front).WEBP");
    cover(&adjacent, "Artist - Album (Front).WEBP", [210, 15, 30]);
    assert_eq!(
        scan.changed(&source, std::slice::from_ref(&named))
            .await
            .unwrap()
            .inspected,
        1
    );
    let releases = repo
        .page(&corpus, &browse(library, "albums", ""))
        .await
        .unwrap();
    assert!(releases.entries.iter().all(|v| v.cover_revision.is_some()));
    fs::remove_file(&named).unwrap();
    scan.changed(&source, &[named]).await.unwrap();
    let releases = repo
        .page(&corpus, &browse(library, "albums", ""))
        .await
        .unwrap();
    assert_eq!(
        releases
            .entries
            .iter()
            .filter(|v| v.cover_revision.is_some())
            .count(),
        1
    );

    let entry = &repo
        .page(&corpus, &browse(library, "artists", ""))
        .await
        .unwrap()
        .entries[0];
    let request = ArtworkRequest {
        target: entry.target,
        slot: ArtworkSlot::Cover,
        revision: entry.cover_revision.unwrap(),
    };
    assert!(repo.artwork(&corpus, &request).await.is_ok());
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1")
        .bind(listener).execute(&pool).await.unwrap();
    assert!(repo.artwork(&corpus, &request).await.is_err());
    let denied = access.resolve_corpus(listener).await.unwrap();
    assert!(repo.artwork(&denied, &request).await.is_err());
}

#[tokio::test]
async fn front_before_back_and_unrelated_sidecars() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    cover(&root, "rear.png", [0, 40, 200]);
    cover(&root, "preferred.png", [220, 20, 30]);
    generate(
        &root,
        "Track.flac",
        &[
            "-f",
            "lavfi",
            "-i",
            "sine=duration=0.4",
            "-i",
            "rear.png",
            "-i",
            "preferred.png",
            "-map",
            "0:a",
            "-map",
            "1:v",
            "-map",
            "2:v",
            "-c:v",
            "copy",
            "-disposition:v",
            "attached_pic",
            "-metadata:s:v:0",
            "comment=Cover (back)",
            "-metadata:s:v:1",
            "comment=Cover (front)",
        ],
    );
    fs::write(root.join("Track.flac.ferrex.json"), b"bad").unwrap();
    let item = inspect(&root, LibraryFamily::Music).await.item.unwrap();
    assert!(item.metadata_invalid);
    let Selection::Selected(pic) = &item.artwork[0].selection else {
        panic!()
    };
    let rgb = image::load_from_memory(&pic.jpeg).unwrap().to_rgb8();
    assert!(rgb.get_pixel(0, 0)[0] > 200);
}

#[tokio::test]
async fn large_legacy_ogg_picture_does_not_hide_audio() {
    if !String::from_utf8_lossy(
        &Command::new("ffmpeg")
            .args(["-hide_banner", "-encoders"])
            .output()
            .unwrap()
            .stdout,
    )
    .contains("libopus")
    {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let image = image::RgbImage::from_fn(640, 640, |x, y| {
        let n = x + y * 640;
        let n = (n ^ (n >> 16)).wrapping_mul(0x7feb352d);
        let pixel = (n ^ (n >> 15)).wrapping_mul(0x846ca68b);
        image::Rgb([pixel as u8, (pixel >> 9) as u8, (pixel >> 21) as u8])
    });
    image.save(root.join("input.png")).unwrap();
    let bytes = fs::read(root.join("input.png")).unwrap();
    assert!(bytes.len() > 256 * 1024);
    let meta = format!(
        ";FFMETADATA1\ntitle=Legacy\nCOVERART={}\n",
        STANDARD.encode(&bytes)
    );
    fs::write(root.join("tags"), meta).unwrap();
    generate(
        &root,
        "Legacy.opus",
        &[
            "-f",
            "lavfi",
            "-i",
            "sine=duration=0.4",
            "-f",
            "ffmetadata",
            "-i",
            "tags",
            "-map_metadata",
            "1",
            "-c:a",
            "libopus",
        ],
    );
    let inspected = inspect(&root, LibraryFamily::Music).await;
    let item = inspected.item.unwrap();
    assert_eq!(item.fields.title.as_deref(), Some("Legacy"));
    let Selection::Selected(pic) = &item.artwork[0].selection else {
        panic!()
    };
    assert!(pic.provenance.starts_with("embedded:tag:"));
    assert_eq!((pic.width, pic.height), (640, 640));
}
