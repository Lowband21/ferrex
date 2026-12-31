#![cfg(feature = "scan-runtime")]
//! Exercise real demuxers, attached art and a file-only metadata import.
use ferrex_core::{
    api::types::catalog::{Content, ItemKind, LibraryFamily},
    domain::scan::{
        actors::folder::ScannerFileFilterPolicy,
        catalog::{
            ArtworkSlot, Inspection, MediaTools, Selection, list_folder,
        },
    },
};
use std::{fs, path::Path, process::Command};

fn generate(root: &Path, name: &str, args: &[&str]) {
    let created = Command::new("ffmpeg")
        .current_dir(root)
        .args(["-hide_banner", "-v", "error", "-nostdin", "-threads", "1"])
        .args(args)
        .arg(name)
        .output()
        .unwrap();
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
}

fn camera(root: &Path, name: &str) {
    generate(
        root,
        name,
        &[
            "-f",
            "lavfi",
            "-i",
            "color=black:size=80x60:rate=1:duration=42",
            "-an",
            "-c:v",
            "mjpeg",
            "-threads",
            "1",
        ],
    );
}

fn cover(root: &Path, name: &str, color: [u8; 3]) {
    image::RgbImage::from_pixel(100, 50, image::Rgb(color))
        .save(root.join(name))
        .unwrap();
}

async fn inspect(root: &Path, family: LibraryFamily) -> Inspection {
    let mut folder = list_folder(
        root,
        Path::new(""),
        family,
        &ScannerFileFilterPolicy::default(),
    )
    .await
    .unwrap();
    assert_eq!(folder.candidates.len(), 1);
    folder
        .candidates
        .pop()
        .unwrap()
        .inspect(&MediaTools::default())
        .await
        .unwrap()
}

#[tokio::test]
async fn camera_clip_and_external_art_survive_offline_edits_and_unsafe_references()
 {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().canonicalize().unwrap();
    let family = LibraryFamily::PersonalVideos;
    camera(root, "Trip.avi");
    let result = inspect(root, family).await;
    let facts = result.streams.unwrap();
    assert_eq!(facts.content, Content::Video);
    assert_eq!(facts.duration_ms, Some(42_000));
    assert_eq!(facts.video_codec.as_deref(), Some("mjpeg"));
    let item = result.item.unwrap();
    assert_eq!(item.fields.title.as_deref(), Some("Trip"));
    assert!(
        item.artwork
            .iter()
            .all(|a| matches!(a.selection, Selection::Absent))
    );
    cover(root, "Trip-poster.jpg", [255, 0, 0]);
    cover(root, "poster.jpg", [255, 255, 0]);
    cover(root, "Trip-fanart.png", [0, 255, 255]);
    let named = inspect(root, family).await.item.unwrap();
    assert!(
        matches!(&named.artwork[0].selection,Selection::Selected(p) if p.provenance=="Trip-poster.jpg")
    );
    fs::create_dir(root.join("art")).unwrap();
    cover(root, "art/cover.jpg", [0, 0, 255]);
    let metadata = |path: &str| {
        serde_json::json!({
        "@context":{"@vocab":"https://schema.org/"},"@type":"VideoObject",
        "name":"Crossing","contentUrl":{"@id":"Trip.avi"},"image":{"@id":path}
    }).to_string()
    };
    let sidecar = root.join("Trip.jsonld");
    fs::write(&sidecar, metadata("art/cover.jpg")).unwrap();
    let explicit = inspect(root, family).await.item.unwrap();
    assert_eq!(explicit.kind, ItemKind::PersonalVideo);
    assert_eq!(explicit.fields.title.as_deref(), Some("Crossing"));
    assert!(
        matches!(&explicit.artwork[0].selection,Selection::Selected(p)
        if p.provenance=="art/cover.jpg" && p.width==100 && p.height==50)
    );
    assert!(
        explicit
            .artwork
            .iter()
            .any(|a| a.slot == ArtworkSlot::Backdrop
                && matches!(a.selection, Selection::Selected(_)))
    );
    assert_eq!(
        fs::read_to_string(&sidecar).unwrap(),
        metadata("art/cover.jpg")
    );
    for unsafe_ref in [
        "../outside.jpg",
        "art/../../outside.jpg",
        "https://example.invalid/p.jpg",
        "/tmp/file.jpg",
        "%2e%2e/out.jpg",
        "data:image/png,foo",
    ] {
        fs::write(&sidecar, metadata(unsafe_ref)).unwrap();
        let rejected = inspect(root, family).await.item.unwrap();
        assert!(rejected.metadata_invalid);
        assert!(matches!(rejected.artwork[0].selection, Selection::Invalid));
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            root.join("poster.jpg"),
            root.join("link.jpg"),
        )
        .unwrap();
        fs::write(&sidecar, metadata("link.jpg")).unwrap();
        assert!(matches!(
            inspect(root, family).await.item.unwrap().artwork[0].selection,
            Selection::Invalid
        ));
    }
    let mismatch = inspect(root, LibraryFamily::Music).await;
    assert!(mismatch.item.is_none() && mismatch.streams.is_some());
}

#[tokio::test]
async fn attached_picture_does_not_turn_a_recording_into_a_movie() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().canonicalize().unwrap();
    cover(root, "embedded.jpg", [25, 50, 70]);
    generate(
        root,
        "Track.flac",
        &[
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=1",
            "-i",
            "embedded.jpg",
            "-map",
            "0:a",
            "-map",
            "1:v",
            "-c:a",
            "flac",
            "-c:v",
            "copy",
            "-disposition:v:0",
            "attached_pic",
            "-metadata",
            "title=Opening",
            "-metadata",
            "artist=Band",
        ],
    );
    let audio = inspect(root, LibraryFamily::Music).await;
    let facts = audio.streams.unwrap();
    assert_eq!(facts.content, Content::Audio);
    assert!(facts.video_codec.is_none());
    assert_eq!(facts.audio_codec.as_deref(), Some("flac"));
    let item = audio.item.unwrap();
    assert_eq!(item.kind, ItemKind::Recording);
    assert_eq!(item.fields.title.as_deref(), Some("Opening"));
    assert_eq!(item.fields.creator.as_deref(), Some("Band"));
    assert!(
        matches!(&item.artwork[0].selection,Selection::Selected(p) if p.provenance.starts_with("embedded:"))
    );
    let second = tempfile::tempdir().unwrap();
    let second = &second.path().canonicalize().unwrap();
    generate(
        second,
        "Performance.mkv",
        &[
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=1",
            "-f",
            "lavfi",
            "-i",
            "color=red:size=80x60:rate=2:duration=1",
            "-c:v",
            "ffv1",
            "-c:a",
            "flac",
        ],
    );
    let video = inspect(second, LibraryFamily::Music).await;
    assert_eq!(video.streams.unwrap().content, Content::AudioVideo);
    assert_eq!(video.item.unwrap().kind, ItemKind::Recording);
}

#[tokio::test]
async fn creator_fields_are_optional_and_a_shared_stem_requires_an_explicit_target()
 {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().canonicalize().unwrap();
    camera(root, "Clip.avi");
    let family = LibraryFamily::CreatorVideos;
    assert!(
        inspect(root, family)
            .await
            .item
            .unwrap()
            .fields
            .source
            .is_none()
    );
    fs::write(root.join("Clip.info.json"),serde_json::json!({
        "title":"Uploaded","id":"video-01","extractor_key":"YouTube","channel":"Example",
        "upload_date":"20241231","playlist_id":"list-1","playlist_index":4,
        "http_headers":{"Cookie":"discard_this"},"url":"https://example.invalid/discard_this"
    }).to_string()).unwrap();
    let fields = inspect(root, family).await.item.unwrap().fields;
    assert_eq!(fields.creator.as_deref(), Some("Example"));
    assert_eq!(fields.published_on.unwrap().to_string(), "2024-12-31");
    assert!(!format!("{fields:?}").contains("discard_this"));
    let source = fields.source.unwrap();
    assert_eq!(source.site, "youtube");
    assert_eq!(source.playlist_position, Some(3));
    fs::copy(root.join("Clip.avi"), root.join("Clip.mkv")).unwrap();
    cover(root, "Clip-poster.jpg", [0, 255, 0]);
    cover(root, "poster.jpg", [255, 0, 0]);
    fs::write(
        root.join("Clip.jsonld"),
        serde_json::json!({
            "@context":{"@vocab":"https://schema.org/"},"@type":"VideoObject",
            "contentUrl":{"@id":"Clip.avi"},"image":{"@id":"Clip-poster.jpg"}
        })
        .to_string(),
    )
    .unwrap();
    // A NAS keeps small copies of films in a folder of its own.
    fs::create_dir(root.join("@eaDir")).unwrap();
    fs::copy(root.join("Clip.avi"), root.join("@eaDir/Clip.avi")).unwrap();
    let copies = list_folder(
        root,
        Path::new("@eaDir"),
        family,
        &ScannerFileFilterPolicy::default(),
    )
    .await
    .unwrap();
    assert!(copies.candidates.is_empty());
    let folder = list_folder(
        root,
        Path::new(""),
        family,
        &ScannerFileFilterPolicy::default(),
    )
    .await
    .unwrap();
    assert!(folder.directories.is_empty());
    assert_eq!(folder.candidates.len(), 2);
    for candidate in folder.candidates {
        let selected = candidate.relative == Path::new("Clip.avi");
        let item = candidate
            .inspect(&MediaTools::default())
            .await
            .unwrap()
            .item
            .unwrap();
        assert!(item.fields.source.is_none());
        assert_eq!(
            matches!(item.artwork[0].selection, Selection::Selected(_)),
            selected
        );
    }
    fs::write(root.join(".ignore"), "").unwrap();
    assert!(
        list_folder(
            root,
            Path::new(""),
            family,
            &ScannerFileFilterPolicy::default()
        )
        .await
        .unwrap()
        .candidates
        .is_empty()
    );
}

use ferrex_core::{
    api::types::catalog::{
        ArtworkRequest, Bookmark, ChangesRequest, Locator, OpenRequest,
        Outputs, PageRequest, Presentation, RegisterLibrary, ResourceRequest,
        SavePosition, SetMembership,
    },
    database::{
        repositories::{
            catalog::PostgresCatalogRepository,
            content_access::PostgresContentAccessRepository,
        },
        repository_ports::content_access::ContentAccessRepository,
    },
    domain::scan::orchestration::catalog::CatalogScanner,
};
use sqlx::PgPool;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use uuid::Uuid;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn private_clip_scan_read_replace_art_move_and_revoke(pool: PgPool) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("home");
    fs::create_dir(&root).unwrap();
    camera(&root, "Trip.avi");
    let owner = Uuid::new_v4();
    let viewer = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,'owner','Owner'),($2,'viewer','Viewer')")
        .bind(owner).bind(viewer).execute(&pool).await.unwrap();
    let access = PostgresContentAccessRepository::new(pool.clone());
    let repo = PostgresCatalogRepository::new(pool.clone());
    let create = RegisterLibrary {
        name: "Personal".into(),
        family: LibraryFamily::PersonalVideos,
        roots: vec!["home".into()],
        watch_for_changes: true,
    };
    let first = access.resolve_corpus(owner).await.unwrap();
    let mut bad = create.clone();
    bad.roots = vec!["../other".into()];
    assert!(repo.register(&first, &base, &bad).await.is_err());
    let library = repo.register(&first, &base, &create).await.unwrap().id;
    let account = access.resolve_corpus(owner).await.unwrap();
    let denied = access.resolve_corpus(viewer).await.unwrap();
    let source = repo.scan_source(&account, library).await.unwrap();
    assert!(repo.scan_source(&denied, library).await.is_err());
    assert_eq!(repo.watched_sources().await.unwrap().len(), 1);
    let parent=sqlx::query("INSERT INTO libraries(name,library_type,paths) VALUES('overlap','movies',ARRAY[$1])")
        .bind(base.to_str().unwrap()).execute(&pool).await;
    assert!(parent.is_err());
    #[cfg(unix)]
    {
        use ferrex_core::infra::media::catalog_file::resolve_configured_root;
        let alias = base.join("alias");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        let hidden = resolve_configured_root(&alias.join("not-mounted"))
            .await
            .unwrap();
        assert_eq!(hidden, root.join("not-mounted"));
        let escaped=sqlx::query("INSERT INTO libraries(name,library_type,paths) VALUES('alias','movies',ARRAY[$1])")
            .bind(hidden.to_str().unwrap()).execute(&pool).await;
        assert!(escaped.is_err());
        bad.roots = vec!["alias".into()];
        assert!(repo.register(&account, &base, &bad).await.is_err());
    }
    let scan = CatalogScanner::new(
        repo.clone(),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );
    let initial = scan.full(&source).await.unwrap();
    assert_eq!(initial.published, 1);
    let page = PageRequest {
        filter: None,
        library,
        cursor: None,
        limit: 10,
    };
    assert!(repo.page(&denied, &page).await.is_err());
    let first = repo.page(&account, &page).await.unwrap();
    let target = first.entries[0].target;
    assert_eq!(first.entries[0].title, "Trip");
    assert!(first.entries[0].cover_revision.is_none());
    let request = OpenRequest {
        target,
        edition: None,
        rendition: None,
        presentation: Presentation::Video,
        outputs: Outputs {
            video: true,
            ..Outputs::default()
        },
    };
    assert!(repo.open(&denied, &request).await.is_err());
    let plan = repo.open(&account, &request).await.unwrap();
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
    let mut bytes = Vec::new();
    repo.resource(&account, &resource)
        .await
        .unwrap()
        .file
        .read_to_end(&mut bytes)
        .await
        .unwrap();
    assert_eq!(bytes, fs::read(root.join("Trip.avi")).unwrap());
    let command = SavePosition {
        operation_id: Uuid::new_v4(),
        expected_revision: 0,
        rendition: plan.manifest.rendition,
        bookmark: Bookmark {
            target,
            edition: plan.manifest.edition,
            manifest_revision: plan.manifest.revision,
            location: Locator::Time {
                part: part.id,
                offset_ms: 20000,
            },
        },
    };
    let receipt = repo.save_position(&account, &command).await.unwrap();
    let poster = root.join("Trip-poster.jpg");
    cover(&root, "Trip-poster.jpg", [255, 0, 0]);
    assert_eq!(
        scan.changed(&source, std::slice::from_ref(&poster))
            .await
            .unwrap()
            .published,
        1
    );
    let with_cover = repo.page(&account, &page).await.unwrap();
    let mut art = ArtworkRequest {
        target,
        slot: ArtworkSlot::Cover,
        revision: with_cover.entries[0].cover_revision.unwrap(),
    };
    let old_jpeg = repo.artwork(&account, &art).await.unwrap();
    assert!(repo.artwork(&denied, &art).await.is_err());
    fs::write(&poster, b"partial").unwrap();
    let broken = scan
        .changed(&source, std::slice::from_ref(&poster))
        .await
        .unwrap();
    assert_eq!(broken.warnings, 1);
    assert_eq!(repo.artwork(&account, &art).await.unwrap(), old_jpeg);
    cover(&root, "Trip-poster.jpg", [0, 0, 255]);
    assert_eq!(scan.changed(&source, &[poster]).await.unwrap().published, 1);
    let current = repo.page(&account, &page).await.unwrap();
    assert!(repo.artwork(&account, &art).await.is_err());
    art.revision = current.entries[0].cover_revision.unwrap();
    assert_ne!(repo.artwork(&account, &art).await.unwrap(), old_jpeg);
    let stable = scan.full(&source).await.unwrap();
    assert_eq!((stable.unchanged, stable.published), (1, 0));
    assert_eq!(repo.page(&account, &page).await.unwrap(), current);
    let refreshed = repo.open(&account, &request).await.unwrap();
    assert_eq!(refreshed.manifest, plan.manifest);
    assert_eq!(refreshed.position.unwrap().bookmark, command.bookmark);
    assert_eq!(
        repo.save_position(&account, &command).await.unwrap(),
        receipt
    );
    let changes = repo
        .changes(
            &account,
            &ChangesRequest {
                library,
                after: first.revision,
                limit: 1,
            },
        )
        .await
        .unwrap();
    assert_eq!(changes.entries[0].target, target);
    assert_eq!(changes.through, current.revision);
    assert!(repo.resource(&denied, &resource).await.is_err());

    let mut share = SetMembership {
        library,
        account_id: viewer,
        shared: true,
    };
    repo.set_membership(&account, &share).await.unwrap();
    let shared = access.resolve_corpus(viewer).await.unwrap();
    assert!(repo.resource(&shared, &resource).await.is_err());
    let viewer_plan = repo.open(&shared, &request).await.unwrap();
    let mut other_resource = resource.clone();
    other_resource.lease_id = viewer_plan.lease.unwrap().id;
    assert!(repo.resource(&shared, &other_resource).await.is_ok());
    assert!(repo.artwork(&shared, &art).await.is_ok());
    assert!(repo.scan_source(&shared, library).await.is_err());
    repo.save_position(&shared, &command).await.unwrap();
    share.shared = false;
    repo.set_membership(&account, &share).await.unwrap();
    // Taking away what is gone changes nothing.
    repo.set_membership(&account, &share).await.unwrap();
    let recorded: Vec<(String, bool)> = sqlx::query_as(
        "SELECT summary, private FROM server_changes ORDER BY changed_at",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        recorded,
        [
            ("Added the library Personal".into(), true),
            ("Shared the library Personal with viewer".into(), true),
            (
                "Stopped sharing the library Personal with viewer".into(),
                true
            ),
        ]
    );
    assert!(repo.page(&shared, &page).await.is_err());
    assert!(repo.resource(&shared, &other_resource).await.is_err());
    assert!(repo.save_position(&shared, &command).await.is_err());
    assert!(repo.artwork(&shared, &art).await.is_err());

    let elsewhere = base.join("offline");
    fs::rename(&root, &elsewhere).unwrap();
    assert!(scan.full(&source).await.is_err());
    assert_eq!(repo.page(&account, &page).await.unwrap(), current);
    fs::rename(&elsewhere, &root).unwrap();
    #[cfg(unix)]
    {
        fs::rename(root.join("Trip.avi"), root.join("Renamed.avi")).unwrap();
        scan.full(&source).await.unwrap();
        let moved = repo.page(&account, &page).await.unwrap();
        assert_eq!(moved.entries.len(), 1);
        assert_eq!(moved.entries[0].target, target);
        assert_eq!(moved.entries[0].title, "Renamed");
        assert_eq!(
            repo.open(&account, &request).await.unwrap().manifest,
            plan.manifest
        );
        assert!(repo.resource(&account, &resource).await.is_ok());
        fs::write(root.join("Renamed.avi"), "replacement").unwrap();
        assert!(repo.resource(&account, &resource).await.is_err());
        assert_eq!(scan.full(&source).await.unwrap().quarantined, 1);
        assert!(
            !repo.page(&account, &page).await.unwrap().entries[0].available
        );
        assert!(repo.open(&account, &request).await.is_err());
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn creator_metadata_arriving_later_never_turns_an_import_into_a_network_source(
    pool: PgPool,
) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("downloads");
    fs::create_dir(&root).unwrap();
    camera(&root, "Clip.avi");
    let user = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,'owner','Owner')")
        .bind(user).execute(&pool).await.unwrap();
    let repo = PostgresCatalogRepository::new(pool.clone());
    let access = PostgresContentAccessRepository::new(pool.clone());
    let account = access.resolve_corpus(user).await.unwrap();
    let library = repo
        .register(
            &account,
            &base,
            &RegisterLibrary {
                name: "Creators".into(),
                family: LibraryFamily::CreatorVideos,
                roots: vec!["downloads".into()],
                watch_for_changes: false,
            },
        )
        .await
        .unwrap()
        .id;
    let account = access.resolve_corpus(user).await.unwrap();
    let source = repo.scan_source(&account, library).await.unwrap();
    let scan = CatalogScanner::new(
        repo.clone(),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );
    scan.full(&source).await.unwrap();
    let request = PageRequest {
        filter: None,
        library,
        limit: 1,
        cursor: None,
    };
    let before = repo.page(&account, &request).await.unwrap();
    let info = root.join("Clip.info.json");
    fs::write(&info,serde_json::json!({"title":"Source title","id":"abc_2","extractor_key":"Example",
        "channel":"Publisher","channel_id":"p01","playlist_id":"abc","playlist_index":8,
        "url":"https://example.invalid/never-fetch","http_headers":{"Cookie":"never-persist"}}).to_string()).unwrap();
    scan.changed(&source, std::slice::from_ref(&info))
        .await
        .unwrap();
    let after = repo.page(&account, &request).await.unwrap();
    assert_eq!(after.entries[0].target, before.entries[0].target);
    assert_eq!(after.entries[0].title, "Source title");
    let evidence: (String,String,i32,String)=sqlx::query_as("SELECT a.provider,a.external_id,u.playlist_position,c.credited_as
            FROM catalog_aliases a JOIN catalog_uploads u USING(library_id,item_id)
            JOIN catalog_credits c USING(library_id,item_id) WHERE a.library_id=$1")
        .bind(library.0).fetch_one(&pool).await.unwrap();
    assert_eq!(
        evidence,
        (
            "example".to_owned(),
            "abc_2".to_owned(),
            7,
            "Publisher".to_owned()
        )
    );
    fs::remove_file(&info).unwrap();
    assert_eq!(scan.changed(&source, &[info]).await.unwrap().published, 1);
    assert_eq!(
        repo.page(&account, &request).await.unwrap().entries[0].title,
        "Clip"
    );
    let entries: i64 =
        sqlx::query_scalar("SELECT count(*) FROM catalog_uploads")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(entries, 0);
    fs::remove_file(root.join("Clip.avi")).unwrap();
    assert_eq!(scan.full(&source).await.unwrap().unavailable, 1);
    assert!(!repo.page(&account, &request).await.unwrap().entries[0].available);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn music_requires_audio_and_never_promotes_a_poster_or_silent_clip(
    pool: PgPool,
) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("music");
    fs::create_dir(&root).unwrap();
    camera(&root, "Silent.avi");
    cover(&root, "Silent-poster.jpg", [0, 255, 0]);
    generate(
        &root,
        "Song.flac",
        &[
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=220:duration=1",
            "-c:a",
            "flac",
        ],
    );
    generate(
        &root,
        "Concert.mkv",
        &[
            "-f",
            "lavfi",
            "-i",
            "color=size=80x60:rate=1:duration=1",
            "-f",
            "lavfi",
            "-i",
            "sine=duration=1",
            "-c:a",
            "flac",
            "-c:v",
            "ffv1",
        ],
    );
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
                name: "Music".into(),
                family: LibraryFamily::Music,
                roots: vec!["music".into()],
                watch_for_changes: false,
            },
        )
        .await
        .unwrap()
        .id;
    let corpus = access.resolve_corpus(account).await.unwrap();
    let source = repo.scan_source(&corpus, library).await.unwrap();
    let scan = CatalogScanner::new(
        repo.clone(),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );
    let report = scan.full(&source).await.unwrap();
    assert_eq!((report.published, report.quarantined), (2, 1));
    let request = PageRequest {
        filter: None,
        library,
        limit: 5,
        cursor: None,
    };
    let before = repo.page(&corpus, &request).await.unwrap();
    assert_eq!(before.entries.len(), 2);
    for entry in &before.entries {
        assert_eq!(entry.known_kind(), Some(ItemKind::Recording));
        let mut open = OpenRequest {
            target: entry.target,
            edition: None,
            rendition: None,
            presentation: Presentation::Audio,
            outputs: Outputs {
                video: true,
                audio: true,
                ..Outputs::default()
            },
        };
        let plan = repo.open(&corpus, &open).await.unwrap();
        assert_eq!(plan.presentation, Presentation::Audio);
        open.presentation = Presentation::Video;
        assert_eq!(
            repo.open(&corpus, &open).await.is_ok(),
            entry.title == "Concert"
        );
        open.presentation = Presentation::Visualize;
        assert!(repo.open(&corpus, &open).await.is_err());
        open.outputs.visualization = true;
        assert_eq!(
            repo.open(&corpus, &open).await.unwrap().manifest,
            plan.manifest
        );
    }
    cover(&root, "Song-poster.jpg", [255, 0, 0]);
    let edit = scan
        .changed(&source, &[root.join("Song-poster.jpg")])
        .await
        .unwrap();
    assert_eq!(
        (edit.inspected, edit.published, edit.quarantined),
        (1, 1, 0)
    );
    let before = repo.page(&corpus, &request).await.unwrap();
    assert!(
        before
            .entries
            .iter()
            .all(|t| t.cover_revision.is_some() == (t.title == "Song"))
    );
    // Leave a deliberately curated resource in the same folder. A rescan
    // should retain the existing work even after detaching its auto-import.
    sqlx::query("DELETE FROM catalog_local_bindings WHERE library_id=$1")
        .bind(library.0)
        .execute(&pool)
        .await
        .unwrap();
    let report = scan.full(&source).await.unwrap();
    assert_eq!(
        (report.published, report.unchanged, report.quarantined),
        (0, 2, 1)
    );
    assert_eq!(repo.page(&corpus, &request).await.unwrap(), before);
}

use ferrex_core::api::types::catalog::{
    CatalogFilter, ChildrenRequest, ItemRef, LibraryId,
};
use ferrex_core::database::repositories::catalog::CatalogFeatures;

fn browse(library: LibraryId, view: &str, query: &str) -> PageRequest {
    PageRequest {
        library,
        limit: 32,
        cursor: None,
        filter: Some(CatalogFilter {
            view: view.into(),
            query: query.into(),
        }),
    }
}

fn ordered(parent: ItemRef, scheme: &str) -> ChildrenRequest {
    ChildrenRequest {
        parent,
        scheme: scheme.into(),
        cursor: None,
        limit: 32,
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn tagged_discs_share_a_release_and_videos_stay_out_of_the_audio_order(
    pool: PgPool,
) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("songs");
    fs::create_dir_all(&root).unwrap();
    for (file, title, disc, hz) in [
        ("A.flac", "Second", "2/2", "270"),
        ("B.flac", "First", "1/2", "360"),
    ] {
        generate(
            &root,
            file,
            &[
                "-f",
                "lavfi",
                "-i",
                &format!("sine=frequency={hz}:duration=2"),
                "-c:a",
                "flac",
                "-metadata",
                &format!("title={title}"),
                "-metadata",
                "artist=Test Ensemble",
                "-metadata",
                "album_artist=Test Ensemble",
                "-metadata",
                "album=Listening Test",
                "-metadata",
                &format!("disc={disc}"),
                "-metadata",
                "track=1/1",
                "-metadata",
                "genre=Test",
                "-metadata",
                if file == "B.flac" {
                    "composer=Ann"
                } else {
                    "composer=Anna"
                },
                "-metadata",
                "MUSICBRAINZ_RELEASEGROUPID=3d0d7c88-9df8-4157-ae19-000000000101",
                "-metadata",
                "REPLAYGAIN_TRACK_GAIN=-3.50 dB",
            ],
        );
    }
    generate(
        &root,
        "Visual.mkv",
        &[
            "-f",
            "lavfi",
            "-i",
            "color=size=80x60:rate=1:duration=2",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=360:duration=2",
            "-c:v",
            "ffv1",
            "-c:a",
            "flac",
            "-metadata",
            "title=First with picture",
            "-metadata",
            "album=Listening Test",
            "-metadata",
            "album_artist=Test Ensemble",
            "-metadata",
            "artist=Test Ensemble",
        ],
    );
    for name in ["B.flac", "Visual.mkv"] {
        fs::write(
            root.join(format!("{name}.ferrex.json")),
            r#"{"recording":"first","same_timeline":true}"#,
        )
        .unwrap();
    }
    use ferrex_core::api::types::catalog::PlaylistAction;
    fs::write(
        root.join("Rotation.m3u8"),
        "#EXTM3U\nB.flac\nA.flac\nB.flac\nVisual.mkv\n",
    )
    .unwrap();
    cover(&root, "cover.jpg", [50, 100, 150]);
    fs::write(root.join("B.lrc"), "[00:00.10]begin\n[00:01.00]end\n").unwrap();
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
    assert_eq!((report.published, report.quarantined), (3, 0));
    let front = repo
        .page(&corpus, &browse(library, "library", ""))
        .await
        .unwrap();
    assert_eq!(front.entries.len(), 1);
    let album = &front.entries[0];
    let art = ArtworkRequest {
        target: album.target,
        slot: ArtworkSlot::Cover,
        revision: album.cover_revision.unwrap(),
    };
    assert!(!repo.artwork(&corpus, &art).await.unwrap().is_empty());
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM ferrex.catalog_pictures WHERE library_id=$1"
        )
        .bind(library.0)
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
    );
    assert_eq!(album.known_kind(), Some(ItemKind::Release));
    assert_eq!(
        repo.page(&corpus, &browse(library, "artists", "Ensemble"))
            .await
            .unwrap()
            .entries
            .len(),
        1
    );
    assert_eq!(
        repo.page(&corpus, &browse(library, "genres", "Test"))
            .await
            .unwrap()
            .entries
            .len(),
        1
    );
    assert_eq!(
        repo.page(&corpus, &browse(library, "songs", "Test Ensemble"))
            .await
            .unwrap()
            .entries
            .len(),
        2
    );
    let tracks = repo
        .children(&corpus, &ordered(album.target, "album"))
        .await
        .unwrap();
    assert_eq!(
        tracks
            .titles
            .iter()
            .map(|s| s.title.as_str())
            .collect::<Vec<_>>(),
        ["First", "Second"]
    );
    let videos = repo
        .children(&corpus, &ordered(album.target, "videos"))
        .await
        .unwrap();
    assert_eq!(videos.titles.len(), 1);
    assert!(
        tracks.titles[0]
            .byline
            .as_deref()
            .is_some_and(|line| line.contains("Test Ensemble")
                && line.contains("Listening Test")
                && line.starts_with("1.1 · 0:02")),
        "compact music listings distinguish multiple releases and tracks: {:?}",
        tracks.titles[0].byline
    );
    let target = tracks.titles[0].target;
    let composers = repo
        .page(&corpus, &browse(library, "composers", "an"))
        .await
        .unwrap();
    assert_eq!(composers.terms, ["Ann", "Anna"]);
    assert_eq!(composers.entries.len(), 2);
    let exact = repo
        .page(&corpus, &browse(library, "composers", "ANN"))
        .await
        .unwrap();
    assert_eq!(exact.entries.len(), 1);
    assert_eq!(exact.entries[0].target, target);
    let saved = repo
        .playlists(
            &corpus,
            library,
            &PlaylistAction::Create {
                name: "Composer selection".into(),
                items: vec![],
                rule: Some(ferrex_core::api::types::catalog::PlaylistRule {
                    filter: CatalogFilter {
                        view: "composers".into(),
                        query: "Ann".into(),
                    },
                    minimum_rating: 0,
                    favorites_only: false,
                    unplayed_only: false,
                }),
            },
        )
        .await
        .unwrap();
    let selected = repo
        .playlists(
            &corpus,
            library,
            &PlaylistAction::Read {
                list: saved.lists[0].key.clone(),
                cursor: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(selected.entries.len(), 1);
    assert_eq!(selected.entries[0].title.target, target);
    assert!(
        repo.page(&corpus, &browse(library, "composers", "%"))
            .await
            .unwrap()
            .entries
            .is_empty()
    );
    let roots = repo
        .page(&corpus, &browse(library, "folders", ""))
        .await
        .unwrap();
    assert_eq!(roots.entries.len(), 1);
    let folder = &roots.entries[0];
    assert_eq!(folder.known_kind(), Some(ItemKind::MusicFolder));
    assert_eq!(folder.title, "songs");
    let tracks_in_folder = repo
        .children(&corpus, &ordered(folder.target, "songs"))
        .await
        .unwrap();
    assert_eq!(tracks_in_folder.titles, tracks.titles);
    let station = repo
        .page(
            &corpus,
            &browse(library, "radio", &target.item.0.to_string()),
        )
        .await
        .unwrap();
    assert_eq!(station.entries.len(), 2);
    assert_eq!(station.entries[0].target, target);
    assert_eq!(station.entries[1].target, tracks.titles[1].target);
    assert!(station.next.is_none());
    assert!(
        repo.page(
            &corpus,
            &browse(library, "radio", &Uuid::new_v4().to_string())
        )
        .await
        .is_err()
    );
    let media = repo.detail(&corpus, target).await.unwrap().media.unwrap();
    assert_eq!(media.music.unwrap().track_gain_mdb, Some(-3500));
    assert_eq!(media.lyrics.unwrap().line_at(1234, 0), Some(1));
    assert_eq!(media.related.len(), 1);
    assert_eq!(media.related[0].item, videos.titles[0].target.item);
    assert!(media.related[0].video && media.related[0].same_timeline);
    let visual = repo
        .detail(&corpus, videos.titles[0].target)
        .await
        .unwrap()
        .media
        .unwrap();
    assert_eq!(visual.lyrics.unwrap().line_at(1234, 0), Some(1));
    let imported = repo
        .playlists(&corpus, library, &PlaylistAction::Index { after: None })
        .await
        .unwrap()
        .lists
        .remove(0);
    assert!(imported.imported);
    assert_eq!(imported.name, "Rotation");
    let read = PlaylistAction::Read {
        list: imported.key.clone(),
        cursor: None,
    };
    let rows = repo
        .playlists(&corpus, library, &read)
        .await
        .unwrap()
        .entries;
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].title.target, target);
    assert_eq!(rows[2].title.target, target);
    assert_ne!(rows[0].id, rows[2].id);
    assert_eq!(rows[3].title.target, videos.titles[0].target);
    assert!(
        repo.playlists(
            &corpus,
            library,
            &PlaylistAction::Delete { list: imported.key }
        )
        .await
        .is_err()
    );
    // A later walk can use the saved digest without re-probing every song.
    let rescan = CatalogScanner::new(
        repo.clone(),
        ScannerFileFilterPolicy::default(),
        MediaTools {
            ffprobe: root.join("unavailable-probe"),
            ..MediaTools::default()
        },
        Duration::ZERO,
    );
    let stable = rescan.full(&source).await.unwrap();
    assert_eq!((stable.unchanged, stable.quarantined), (3, 0));
    assert_eq!(
        repo.playlists(&corpus, library, &read)
            .await
            .unwrap()
            .entries,
        rows
    );
    fs::write(
        root.join("Rotation.m3u8"),
        "#EXTM3U\n../outside.mp3\nhttps://invalid.test/audio\n",
    )
    .unwrap();
    assert!(scan.full(&source).await.unwrap().warnings > 0);
    assert_eq!(
        repo.playlists(&corpus, library, &read)
            .await
            .unwrap()
            .entries,
        rows
    );
    assert_eq!(
        repo.children(&corpus, &ordered(album.target, "album"))
            .await
            .unwrap()
            .entries,
        tracks.entries
    );
    cover(&root, "cover.jpg", [170, 20, 40]);
    scan.full(&source).await.unwrap();
    assert!(repo.artwork(&corpus, &art).await.is_err());
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM ferrex.catalog_pictures WHERE library_id=$1"
        )
        .bind(library.0)
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
    );
    let disabled = PostgresCatalogRepository::new(pool.clone())
        .with_features(Default::default());
    generate(
        &root,
        "Alternate.flac",
        &[
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo:d=2",
            "-c:a",
            "flac",
            "-metadata",
            "artist=Test Ensemble",
            "-metadata",
            "album=Listening Test",
            "-metadata",
            "title=Alternate mix",
            "-metadata",
            "ALBUMVERSION=Remastered",
            "-metadata",
            "MUSICBRAINZ_RELEASEGROUPID=3d0d7c88-9df8-4157-ae19-000000000101",
            "-metadata",
            "MUSICBRAINZ_ALBUMID=3d0d7c88-9df8-4157-ae19-000000000102",
        ],
    );
    scan.full(&source).await.unwrap();
    let versions = repo
        .detail(&corpus, album.target)
        .await
        .unwrap()
        .media
        .unwrap()
        .related;
    assert_eq!(versions.len(), 1);
    assert!(versions[0].title.contains("Remastered"));
    let alternate = ItemRef {
        library,
        item: versions[0].item,
    };
    assert_eq!(
        repo.children(&corpus, &ordered(alternate, "album"))
            .await
            .unwrap()
            .titles
            .len(),
        1
    );
    assert_eq!(
        repo.children(&corpus, &ordered(album.target, "album"))
            .await
            .unwrap()
            .entries,
        tracks.entries
    );
    // A tag-only rewrite may use a new inode. Retain the logical track,
    // its favorites and repeated playlist entries only with complete proof.
    sqlx::query("INSERT INTO catalog_viewers(account_id,library_id,item_id,favorite,plays) VALUES($1,$2,$3,true,3)
        ON CONFLICT (account_id,library_id,item_id) DO UPDATE SET favorite=true,plays=3")
        .bind(listener).bind(library.0).bind(target.item.0).execute(&pool).await.unwrap();
    generate(
        &root,
        "Retag.flac",
        &[
            "-i",
            "B.flac",
            "-map",
            "0:a:0",
            "-c:a",
            "copy",
            "-metadata",
            "title=First (corrected)",
        ],
    );
    fs::rename(root.join("Retag.flac"), root.join("B.flac")).unwrap();
    let scan_after = scan.full(&source).await.unwrap();
    assert_eq!(scan_after.quarantined, 0);
    let corrected = repo.detail(&corpus, target).await.unwrap();
    assert_eq!(corrected.summary.title, "First (corrected)");
    let me = corrected.media.unwrap().viewer.unwrap();
    assert!(me.favorite);
    assert_eq!(me.plays, 3);
    let ordered_again = repo
        .children(&corpus, &ordered(album.target, "album"))
        .await
        .unwrap();
    assert_eq!(ordered_again.titles[0].target, target);
    let after = repo
        .playlists(&corpus, library, &read)
        .await
        .unwrap()
        .entries;
    assert_eq!(
        after.iter().map(|e| e.title.target).collect::<Vec<_>>(),
        rows.iter().map(|e| e.title.target).collect::<Vec<_>>()
    );
    // Same container, title, sample rate and duration, different recording.
    generate(
        &root,
        "Other.flac",
        &[
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=44100:cl=mono:d=2",
            "-c:a",
            "flac",
            "-metadata",
            "title=First (corrected)",
        ],
    );
    fs::rename(root.join("Other.flac"), root.join("B.flac")).unwrap();
    assert_eq!(scan.full(&source).await.unwrap().quarantined, 1);
    assert!(
        !repo
            .detail(&corpus, target)
            .await
            .unwrap()
            .summary
            .available
    );
    use ferrex_core::api::types::catalog::{
        LocalRevision, ReviewLocal, ReviewLocalRequest,
    };
    let find = ReviewLocalRequest {
        library: library.0,
        action: ReviewLocal::Find {
            query: "changed file".into(),
            edited: false,
            after: None,
        },
    };
    let pending = repo
        .review_local(&corpus, &find)
        .await
        .unwrap()
        .entries
        .remove(0);
    assert_eq!(pending.retain_audio, Some(false));
    let confirm = |provided, commit| ReviewLocalRequest {
        library: library.0,
        action: ReviewLocal::Revise {
            targets: vec![provided],
            revision: LocalRevision::Retag { keep: true },
            commit,
        },
    };
    let preview = repo
        .review_local(&corpus, &confirm(pending.target.clone(), false))
        .await
        .unwrap();
    assert!(
        preview.entries[0]
            .proposed
            .as_ref()
            .unwrap()
            .contains("same recording")
    );
    repo.review_local(&corpus, &confirm(pending.target.clone(), true))
        .await
        .unwrap();
    // A new change after confirmation requires a new review.
    generate(
        &root,
        "Third.flac",
        &[
            "-i",
            "B.flac",
            "-c:a",
            "copy",
            "-metadata",
            "title=Different candidate",
        ],
    );
    fs::rename(root.join("Third.flac"), root.join("B.flac")).unwrap();
    assert_eq!(scan.full(&source).await.unwrap().quarantined, 1);
    assert!(
        repo.review_local(&corpus, &confirm(pending.target, true))
            .await
            .is_err()
    );
    let updated = repo
        .review_local(&corpus, &find)
        .await
        .unwrap()
        .entries
        .remove(0);
    assert_eq!(updated.retain_audio, Some(false));
    repo.review_local(&corpus, &confirm(updated.target, true))
        .await
        .unwrap();
    assert_eq!(scan.full(&source).await.unwrap().quarantined, 0);
    assert!(
        repo.review_local(&corpus, &find)
            .await
            .unwrap()
            .entries
            .is_empty()
    );
    let after = repo.detail(&corpus, target).await.unwrap();
    assert!(after.summary.available);
    assert_eq!(after.summary.title, "Different candidate");
    assert!(after.media.unwrap().viewer.unwrap().favorite);

    #[cfg(unix)]
    {
        // An editor writes new tags in place and changes the filename in
        // one operation. The old path vanished but the audio has not.
        generate(
            &root,
            "../tags.flac",
            &[
                "-i",
                "B.flac",
                "-map",
                "0:a:0",
                "-c:a",
                "copy",
                "-metadata",
                "title=Moved and tagged",
            ],
        );
        fs::copy(base.join("tags.flac"), root.join("B.flac")).unwrap();
        let moved = root.join("Moved.flac");
        fs::rename(root.join("B.flac"), &moved).unwrap();
        let result = scan.full(&source).await.unwrap();
        assert_eq!(result.quarantined, 0);
        let live = repo.detail(&corpus, target).await.unwrap();
        assert!(live.summary.available);
        assert_eq!(live.summary.title, "Moved and tagged");
        assert!(live.media.unwrap().viewer.unwrap().favorite);

        // Neither a second path to the same file nor a reused file key
        // with different samples may inherit the original favorite.
        let duplicate = root.join("Link.flac");
        fs::hard_link(&moved, &duplicate).unwrap();
        scan.full(&source).await.unwrap();
        let copies = repo
            .page(&corpus, &browse(library, "songs", "Moved and tagged"))
            .await
            .unwrap();
        assert_eq!(copies.entries.len(), 2);
        let link = copies.entries.iter().find(|e| e.target != target).unwrap();
        let extra = repo.detail(&corpus, link.target).await.unwrap();
        assert!(!extra.media.unwrap().viewer.unwrap().favorite);

        // Use an independent file from here. Its identity is unambiguous.
        let old = root.join("A.flac");
        let original = tracks.titles[1].target;
        fs::copy(&moved, &old).unwrap();
        fs::rename(&old, root.join("Reused.flac")).unwrap();
        scan.full(&source).await.unwrap();
        let available = repo
            .page(&corpus, &browse(library, "songs", "Moved and tagged"))
            .await
            .unwrap();
        assert_eq!(available.entries.len(), 3);
        assert!(available.entries.iter().all(|e| e.target != original));
    }
    assert!(disabled.detail(&corpus, target).await.is_err());
    assert!(
        disabled
            .page(&corpus, &browse(library, "songs", ""))
            .await
            .is_err()
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn correcting_a_season_keeps_the_episode_and_position_and_includes_the_film(
    pool: PgPool,
) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("animation");
    fs::create_dir(&root).unwrap();
    camera(&root, "[Studio] Example - 13.avi");
    camera(&root, "Example Movie.avi");
    let sidecar = root.join("[Studio] Example - 13.ferrex.json");
    let edit = |season: u16, episode: &str| {
        fs::write(&sidecar, serde_json::json!({
            "series": "Example", "title": "Arrival", "aliases": ["例", "Rei"],
            "episode_key":"example-episode", "timeline":"master", "cut":"TV",
            "season": season, "episode": episode, "absolute":"13", "order":10, "disc_order":2, "broadcast":1,
            "chronological":2, "released":"2023-03-09",
            "markers":[{"kind":"opening","start_ms":5000,"end_ms":8000}]
        }).to_string()).unwrap();
    };
    edit(1, "13");
    fs::write(root.join("Example Movie.ferrex.json"), r#"{"series":"Example","aliases":["Cinematic edition"],"studios":["North"],"cast":["Sample Person"],"format":"Film","order":20,"released":"2022-01-01","disc_order":1,"chronological":1}"#).unwrap();
    let viewer = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,'viewer','Viewer')")
        .bind(viewer).execute(&pool).await.unwrap();
    let access = PostgresContentAccessRepository::new(pool.clone());
    let repo = PostgresCatalogRepository::new(pool.clone()).with_features(
        CatalogFeatures {
            anime: true,
            ..Default::default()
        },
    );
    let library = repo
        .register(
            &access.resolve_corpus(viewer).await.unwrap(),
            &base,
            &RegisterLibrary {
                name: "Animation".into(),
                family: LibraryFamily::MixedVideo,
                roots: vec!["animation".into()],
                watch_for_changes: false,
            },
        )
        .await
        .unwrap()
        .id;
    let corpus = access.resolve_corpus(viewer).await.unwrap();
    let source = repo.scan_source(&corpus, library).await.unwrap();
    let scan = CatalogScanner::new(
        repo.clone(),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );
    assert_eq!(scan.full(&source).await.unwrap().published, 0);
    approve_local_releases(&repo, &corpus, library, 2).await;
    let shows = repo
        .page(&corpus, &browse(library, "series", "例"))
        .await
        .unwrap();
    assert_eq!(shows.entries.len(), 1);
    let show = shows.entries[0].target;
    for term in ["Cinematic edition", "Sample Person", "North", "Winter 2022"] {
        assert_eq!(
            repo.page(&corpus, &browse(library, "series", term))
                .await
                .unwrap()
                .entries
                .first()
                .map(|s| s.target),
            Some(show),
            "{term}"
        );
    }
    let story = repo
        .children(&corpus, &ordered(show, "story"))
        .await
        .unwrap();
    assert_eq!(story.entries.len(), 2);
    assert_eq!(story.titles[1].known_kind(), Some(ItemKind::Movie));
    let target = story.titles[0].target;
    for scheme in ["release", "chronological", "disc"] {
        let order = repo
            .children(&corpus, &ordered(show, scheme))
            .await
            .unwrap();
        assert_eq!(order.titles[0].target, story.titles[1].target);
        assert_eq!(order.titles[1].target, target);
    }
    assert_eq!(
        repo.children(&corpus, &ordered(show, "absolute"))
            .await
            .unwrap()
            .titles[0]
            .target,
        target
    );
    let open = OpenRequest {
        target,
        edition: None,
        rendition: None,
        presentation: Presentation::Video,
        outputs: Outputs {
            video: true,
            ..Default::default()
        },
    };
    let plan = repo.open(&corpus, &open).await.unwrap();
    let bookmark = Bookmark {
        target,
        edition: plan.manifest.edition,
        manifest_revision: plan.manifest.revision,
        location: Locator::Time {
            part: plan.manifest.parts[0].id,
            offset_ms: 14000,
        },
    };
    repo.save_position(
        &corpus,
        &SavePosition {
            operation_id: Uuid::new_v4(),
            expected_revision: 0,
            rendition: plan.manifest.rendition,
            bookmark: bookmark.clone(),
        },
    )
    .await
    .unwrap();
    edit(2, "1");
    assert_eq!(
        scan.changed(&source, std::slice::from_ref(&sidecar))
            .await
            .unwrap()
            .awaiting_review,
        1
    );
    let old = repo.detail(&corpus, target).await.unwrap().media.unwrap();
    assert_eq!(old.anime.unwrap().season, Some(1));
    approve_changes(&repo, &corpus, library, 1, false).await;
    let info = repo.detail(&corpus, target).await.unwrap().media.unwrap();
    let tags = info.anime.unwrap();
    assert_eq!(
        (
            tags.season,
            tags.episode.as_deref(),
            tags.absolute.as_deref()
        ),
        (Some(2), Some("1"), Some("13"))
    );
    assert_eq!(info.markers[0].end_ms, 8000);
    assert_eq!(
        repo.open(&corpus, &open)
            .await
            .unwrap()
            .position
            .unwrap()
            .bookmark,
        bookmark
    );
    let seasons = repo
        .children(&corpus, &ordered(show, "season"))
        .await
        .unwrap();
    assert_eq!(seasons.titles.len(), 1);
    assert_eq!(seasons.titles[0].title, "Season 2");

    use ferrex_core::api::types::catalog::{
        LocalCorrection, LocalRevision, ReviewLocal, ReviewLocalRequest,
    };
    let find = ReviewLocalRequest {
        library: library.0,
        action: ReviewLocal::Find {
            query: "Arrival".into(),
            after: None,
            edited: false,
        },
    };
    let before = repo
        .review_local(&corpus, &find)
        .await
        .unwrap()
        .entries
        .remove(0);
    let revision = LocalRevision::Change(Box::new(LocalCorrection {
        volume: Some(3),
        number: Some("2.5".into()),
        alias: Some("Alternate".into()),
        ..Default::default()
    }));
    let amend = |version, revision, commit| ReviewLocalRequest {
        library: library.0,
        action: ReviewLocal::Revise {
            targets: vec![version],
            revision,
            commit,
        },
    };
    let inputs = repo
        .review_inputs(&corpus, library.0, std::slice::from_ref(&before.target))
        .await
        .unwrap();
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].relative, before.filename);
    assert!(inputs[0].bytes > 0);
    let multiple = LocalRevision::Matched(vec![
        ferrex_core::api::types::catalog::SuggestedCorrection {
            id: before.target.id,
            fields: LocalCorrection {
                collection: Some("New series".into()),
                episode_key: Some("anidb:episode:23".into()),
                ..Default::default()
            },
        },
    ]);
    let batch = amend(before.target.clone(), multiple, false);
    assert!(
        repo.review_local(&corpus, &batch).await.unwrap().entries[0]
            .proposed
            .as_deref()
            .is_some_and(|s| s.contains("anidb:episode:23"))
    );
    assert!(
        repo.review_local(
            &corpus,
            &amend(before.target.clone(), LocalRevision::Matched(vec![]), true)
        )
        .await
        .is_err()
    );
    let preview = amend(before.target.clone(), revision.clone(), false);
    let proposed = repo
        .review_local(&corpus, &preview)
        .await
        .unwrap()
        .entries
        .remove(0);
    assert!(proposed.proposed.unwrap().contains("S3 E2.5"));
    assert_eq!(
        repo.review_local(&corpus, &find).await.unwrap().entries[0],
        before
    );
    let apply = amend(before.target, revision, true);
    let applied = repo
        .review_local(&corpus, &apply)
        .await
        .unwrap()
        .entries
        .remove(0);
    assert!(applied.corrected && applied.undo);
    assert!(repo.review_local(&corpus, &apply).await.is_err());
    edit(4, "6");
    scan.changed(&source, std::slice::from_ref(&sidecar))
        .await
        .unwrap();
    approve_changes(&repo, &corpus, library, 1, false).await;
    let refreshed = repo
        .review_local(&corpus, &find)
        .await
        .unwrap()
        .entries
        .remove(0);
    assert!(refreshed.scanned.contains("S4 E6"));
    assert!(refreshed.current.contains("S3 E2.5"));
    let stale = amend(applied.target, LocalRevision::Undo, true);
    assert!(repo.review_local(&corpus, &stale).await.is_err());
    repo.review_local(
        &corpus,
        &amend(refreshed.target, LocalRevision::Undo, true),
    )
    .await
    .unwrap();
    let info = repo
        .detail(&corpus, target)
        .await
        .unwrap()
        .media
        .unwrap()
        .anime
        .unwrap();
    assert_eq!((info.season, info.episode.as_deref()), (Some(4), Some("6")));
    assert_eq!(
        repo.open(&corpus, &open)
            .await
            .unwrap()
            .position
            .unwrap()
            .bookmark,
        bookmark
    );

    // Swapping the preferred release never moves a physical bookmark. One
    // watch counts towards the episode and Home continues to the film.
    camera(&root, "[Studio] Example - 13v2.avi");
    let alt = root.join("[Studio] Example - 13v2.ferrex.json");
    let edition = |clock: &str| {
        fs::write(&alt,serde_json::json!({
            "series":"Example","episode":"6","season":4,"order":10,"absolute":"13",
            "episode_key":"example-episode","timeline":clock,"cut":"Disc","preferred_cut":true
        }).to_string()).unwrap();
    };
    edition("extended");
    scan.full(&source).await.unwrap();
    approve_changes(&repo, &corpus, library, 1, false).await;
    let primary = repo
        .children(&corpus, &ordered(show, "story"))
        .await
        .unwrap();
    assert_eq!(primary.titles.len(), 2);
    let chosen = primary.titles[0].target;
    assert_ne!(chosen, target);
    let mut linked = repo
        .detail(&corpus, target)
        .await
        .unwrap()
        .media
        .unwrap()
        .related;
    assert_eq!(linked.len(), 1);
    assert_eq!(linked[0].item, chosen.item);
    assert_eq!(linked[0].title, "Disc");
    assert!(!linked.remove(0).same_timeline);
    assert_eq!(
        repo.page(&corpus, &browse(library, "episodes", ""))
            .await
            .unwrap()
            .entries
            .len(),
        1
    );
    assert!(
        repo.open(
            &corpus,
            &OpenRequest {
                target: chosen,
                ..open.clone()
            }
        )
        .await
        .unwrap()
        .position
        .is_none()
    );
    edition("master");
    scan.changed(&source, std::slice::from_ref(&alt))
        .await
        .unwrap();
    approve_changes(&repo, &corpus, library, 1, false).await;
    assert!(
        repo.detail(&corpus, target)
            .await
            .unwrap()
            .media
            .unwrap()
            .related[0]
            .same_timeline
    );
    let old = repo.open(&corpus, &open).await.unwrap();
    assert_eq!(old.position.as_ref().unwrap().bookmark, bookmark);
    use ferrex_core::api::types::catalog::{
        CatalogDiscoveryRequest, PlaybackEvidence, Scope,
    };
    repo.save_playback(
        &corpus,
        &SavePosition {
            operation_id: Uuid::new_v4(),
            expected_revision: old.position.unwrap().revision,
            rendition: old.manifest.rendition,
            bookmark: Bookmark {
                location: Locator::Time {
                    part: old.manifest.parts[0].id,
                    offset_ms: 0,
                },
                ..bookmark
            },
        },
        Some(&PlaybackEvidence {
            lease: old.lease.unwrap().id,
            played_ms: Some(42000),
            finished: true,
        }),
    )
    .await
    .unwrap();
    let seen = repo
        .detail(&corpus, chosen)
        .await
        .unwrap()
        .media
        .unwrap()
        .viewer
        .unwrap();
    assert!(seen.finished);
    assert_eq!(seen.plays, 1);
    assert_eq!(seen.position_ms, None);
    assert!(
        !repo
            .page(&corpus, &browse(library, "unplayed", ""))
            .await
            .unwrap()
            .entries
            .iter()
            .any(|t| t.target == target || t.target == chosen)
    );
    let home = repo
        .discover(
            &corpus,
            &CatalogDiscoveryRequest {
                recording_shelves: false,
                expected: Scope {
                    server_id: corpus.server_id(),
                    account_id: viewer,
                    policy_revision: corpus.policy_revision(),
                    corpus_revision: corpus.corpus_revision(),
                },
                libraries: vec![library],
                query: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        home.iter()
            .find(|r| r.section == "next")
            .unwrap()
            .entry
            .target,
        story.titles[1].target
    );
    fs::remove_file(root.join("[Studio] Example - 13v2.avi")).unwrap();
    scan.full(&source).await.unwrap();
    let fallback = repo
        .children(&corpus, &ordered(show, "story"))
        .await
        .unwrap();
    assert_eq!(fallback.titles[0].target, target);
    assert_eq!(fallback.titles.len(), 2);
}

#[tokio::test]
async fn music_stream_probe_and_tag_reader_share_one_verified_file() {
    let encoders = Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .unwrap();
    let encoders = String::from_utf8_lossy(&encoders.stdout);
    for (file, encoder, codec) in [
        ("Lossless.m4a", "alac", "alac"),
        ("Travel.m4a", "aac", "aac"),
        ("Master.wav", "pcm_s16le", "pcm_s16le"),
        ("Session.aiff", "pcm_s16be", "pcm_s16be"),
        ("Track.mp3", "libmp3lame", "mp3"),
        ("Speech.opus", "libopus", "opus"),
        ("Cue.ogg", "libvorbis", "vorbis"),
        ("Archive.wv", "wavpack", "wavpack"),
    ] {
        if encoder.starts_with("lib") && !encoders.contains(encoder) {
            continue;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        generate(
            &root,
            file,
            &[
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=stereo:d=0.5",
                "-c:a",
                encoder,
                "-metadata",
                "title=Sample",
                "-metadata",
                "artist=Group",
                "-metadata",
                "album=Collection",
                "-metadata",
                "track=3/9",
            ],
        );
        let scanned = inspect(&root, LibraryFamily::Music).await;
        let streams = scanned
            .streams
            .as_ref()
            .unwrap_or_else(|| panic!("no audio stream in {file}"));
        assert_eq!(streams.content, Content::Audio, "{file}");
        assert_eq!(streams.audio_codec.as_deref(), Some(codec), "{file}");
        let fields = scanned.item.unwrap().fields;
        let audio = fields.notes.unwrap().music.unwrap();
        assert_eq!(audio.sample_rate, Some(48_000), "{file}");
        assert_eq!(audio.channels, Some(2), "{file}");
        if !matches!(encoder, "pcm_s16be" | "pcm_s16le") {
            assert_eq!(fields.title.as_deref(), Some("Sample"), "{file}");
            assert_eq!(audio.artists, ["Group"], "{file}");
            assert_eq!(audio.album.as_deref(), Some("Collection"), "{file}");
            assert_eq!(audio.track, Some(3), "{file}");
        }
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_verified_double_episode_uses_stable_separate_clocks(
    pool: PgPool,
) {
    use ferrex_core::api::types::catalog::{Extent, ResolvedPosition};
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("animation");
    fs::create_dir(&root).unwrap();
    camera(&root, "Harbor S01E01-E02.avi");
    let sidecar = root.join("Harbor S01E01-E02.ferrex.json");
    let edit = |second: &str, start: u64| {
        fs::write(&sidecar,serde_json::json!({
            "series":"Harbor","season":1,"episode":"1-2",
            "episodes":[
                {"key":"left","start_ms":0,"end_ms":20000,"episode":"1","title":"Before"},
                {"key":"right","start_ms":start,"end_ms":42000,"episode":second,"title":"After"}
            ],
            "markers":[{"kind":"opening","start_ms":21000,"end_ms":23000}]
        }).to_string()).unwrap();
    };
    let viewer = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,'viewer','Viewer')")
        .bind(viewer).execute(&pool).await.unwrap();
    let access = PostgresContentAccessRepository::new(pool.clone());
    let repo = PostgresCatalogRepository::new(pool.clone()).with_features(
        CatalogFeatures {
            anime: true,
            ..Default::default()
        },
    );
    let library = repo
        .register(
            &access.resolve_corpus(viewer).await.unwrap(),
            &base,
            &RegisterLibrary {
                name: "Animation".into(),
                family: LibraryFamily::MixedVideo,
                roots: vec!["animation".into()],
                watch_for_changes: false,
            },
        )
        .await
        .unwrap()
        .id;
    let corpus = access.resolve_corpus(viewer).await.unwrap();
    let source = repo.scan_source(&corpus, library).await.unwrap();
    let scan = CatalogScanner::new(
        repo.clone(),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );

    edit("2", 20000);
    assert_eq!(scan.full(&source).await.unwrap().published, 0);
    approve_local_releases(&repo, &corpus, library, 1).await;
    let page = repo
        .page(&corpus, &browse(library, "episodes", ""))
        .await
        .unwrap();
    assert_eq!(page.entries.len(), 2);
    let target = page
        .entries
        .iter()
        .find(|e| e.title == "After")
        .unwrap()
        .target;
    let info = repo.detail(&corpus, target).await.unwrap().media.unwrap();
    assert_eq!(info.markers[0].start_ms, 1000);
    let open = OpenRequest {
        target,
        edition: None,
        rendition: None,
        presentation: Presentation::Video,
        outputs: Outputs {
            video: true,
            ..Default::default()
        },
    };
    let plan = repo.open(&corpus, &open).await.unwrap();
    let selection =
        ferrex_core::api::types::catalog::VideoSelection::from_manifest(
            &plan.manifest,
        )
        .unwrap();
    assert!(selection.episode);
    assert_eq!(
        repo.selected_video(&corpus, selection).await.unwrap(),
        plan.manifest
    );
    let with_gate_off = PostgresCatalogRepository::new(pool.clone())
        .with_features(CatalogFeatures {
            music: true,
            ..Default::default()
        });
    assert!(
        with_gate_off
            .selected_video(&corpus, selection)
            .await
            .is_err()
    );
    let other = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,'otherguest','Other')")
        .bind(other).execute(&pool).await.unwrap();
    let guest = access.resolve_corpus(other).await.unwrap();
    assert_eq!(
        repo.selected_video(&guest, selection).await.unwrap(),
        plan.manifest
    );
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1")
        .bind(other).execute(&pool).await.unwrap();
    assert!(repo.selected_video(&guest, selection).await.is_err());
    assert!(
        repo.selected_video(
            &access.resolve_corpus(other).await.unwrap(),
            selection
        )
        .await
        .is_err()
    );
    let mut stale = selection;
    stale.file = Uuid::new_v4();
    assert!(repo.selected_video(&corpus, stale).await.is_err());
    stale = selection;
    stale.episode = false;
    assert!(repo.selected_video(&corpus, stale).await.is_err());
    let part = &plan.manifest.parts[0];
    assert_eq!(
        part.extent,
        Extent::Segment {
            start_ms: 20000,
            end_ms: 42000
        }
    );
    let resource = ResourceRequest {
        lease_id: plan.lease.unwrap().id,
        target,
        edition: plan.manifest.edition,
        rendition: plan.manifest.rendition,
        part: part.id,
        manifest_revision: plan.manifest.revision,
        asset_revision: part.asset_revision,
    };
    repo.resource(&corpus, &resource).await.unwrap();
    let bookmark = Bookmark {
        target,
        edition: plan.manifest.edition,
        manifest_revision: plan.manifest.revision,
        location: Locator::Time {
            part: part.id,
            offset_ms: 1000,
        },
    };
    repo.save_position(
        &corpus,
        &SavePosition {
            operation_id: Uuid::new_v4(),
            expected_revision: 0,
            rendition: plan.manifest.rendition,
            bookmark: bookmark.clone(),
        },
    )
    .await
    .unwrap();
    edit("3", 20000);
    scan.changed(&source, std::slice::from_ref(&sidecar))
        .await
        .unwrap();
    approve_changes(&repo, &corpus, library, 1, false).await;
    assert_eq!(
        repo.open(&corpus, &open)
            .await
            .unwrap()
            .position
            .unwrap()
            .bookmark,
        bookmark
    );
    assert_eq!(scan.full(&source).await.unwrap().published, 0);
    fs::write(&sidecar, r#"{"series":"Harbor","episode":"1-3"}"#).unwrap();
    scan.changed(&source, std::slice::from_ref(&sidecar))
        .await
        .unwrap();
    assert!(repo.open(&corpus, &open).await.is_ok());
    approve_changes(&repo, &corpus, library, 1, false).await;
    assert!(repo.open(&corpus, &open).await.is_err());
    assert!(repo.selected_video(&corpus, selection).await.is_err());
    assert!(repo.resource(&corpus, &resource).await.is_err());
    let combined = repo
        .page(&corpus, &browse(library, "episodes", ""))
        .await
        .unwrap();
    assert_eq!(combined.entries.len(), 1);
    let whole = repo
        .open(
            &corpus,
            &OpenRequest {
                target: combined.entries[0].target,
                ..open.clone()
            },
        )
        .await
        .unwrap();
    assert_eq!(whole.manifest.parts[0].extent, Extent::Whole);
    assert!(whole.position.is_none());
    edit("3", 20000);
    scan.changed(&source, std::slice::from_ref(&sidecar))
        .await
        .unwrap();
    approve_changes(&repo, &corpus, library, 1, false).await;
    let replaced = repo.open(&corpus, &open).await.unwrap();
    let adjusted =
        ferrex_core::api::types::catalog::VideoSelection::from_manifest(
            &replaced.manifest,
        )
        .unwrap();
    assert_eq!(
        repo.selected_video(&corpus, adjusted).await.unwrap(),
        replaced.manifest
    );
    let saved = replaced.position.unwrap().bookmark;
    assert!(matches!(
        replaced.manifest.resolve(&saved),
        Some(ResolvedPosition::Time {
            source_ms: 21000,
            ..
        })
    ));
    assert!(repo.resource(&corpus, &resource).await.is_err());
    edit("3", 21000);
    scan.changed(&source, std::slice::from_ref(&sidecar))
        .await
        .unwrap();
    approve_changes(&repo, &corpus, library, 1, false).await;
    let changed = repo.open(&corpus, &open).await.unwrap();
    assert!(changed.manifest.resolve(&saved).is_none());
    assert!(repo.selected_video(&corpus, adjusted).await.is_err());
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_franchise_preserves_series_seasons_and_the_exact_episode(
    pool: PgPool,
) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("animation");
    fs::create_dir(&root).unwrap();
    let name = "North Shore";
    for (file, order) in [("Harbour", 10), ("Beacon", 30)] {
        camera(&root, &format!("{file} - 01.avi"));
        fs::write(root.join(format!("{file} - 01.ferrex.json")),serde_json::json!({
            "series":file, "title":format!("{file} starts"), "season":1, "episode":"1",
            "franchise":name, "order":order, "studios":["West Studio"],
            "released":"2021-04-25","format":"Series","genres":["Documentary"]
        }).to_string()).unwrap();
    }
    camera(&root, "Crossing.avi");
    fs::write(
        root.join("Crossing.ferrex.json"),
        serde_json::json!({
            "title":"Crossing", "franchise":name, "order":20
        })
        .to_string(),
    )
    .unwrap();
    let viewer = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,'viewer','Viewer')")
        .bind(viewer).execute(&pool).await.unwrap();
    let access = PostgresContentAccessRepository::new(pool.clone());
    let repo = PostgresCatalogRepository::new(pool.clone()).with_features(
        CatalogFeatures {
            anime: true,
            ..Default::default()
        },
    );
    let library = repo
        .register(
            &access.resolve_corpus(viewer).await.unwrap(),
            &base,
            &RegisterLibrary {
                name: "Animation".into(),
                family: LibraryFamily::MixedVideo,
                roots: vec!["animation".into()],
                watch_for_changes: false,
            },
        )
        .await
        .unwrap()
        .id;
    let corpus = access.resolve_corpus(viewer).await.unwrap();
    let source = repo.scan_source(&corpus, library).await.unwrap();
    let scan = CatalogScanner::new(
        repo.clone(),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );

    assert_eq!(scan.full(&source).await.unwrap().published, 0);
    approve_local_releases(&repo, &corpus, library, 3).await;
    let shows = repo
        .page(&corpus, &browse(library, "series", ""))
        .await
        .unwrap();
    assert_eq!(shows.entries.len(), 2);
    for (view, needle, name) in [
        ("studios", "west", "West Studio"),
        ("premieres", "Spring", "Spring 2021"),
        ("genres", "doc", "Documentary"),
    ] {
        let facet = repo
            .page(&corpus, &browse(library, view, needle))
            .await
            .unwrap();
        assert_eq!(facet.terms, [name]);
        assert_eq!(facet.entries, shows.entries);
    }
    let mut episodes = vec![];
    for show in shows.entries {
        assert!(["Harbour", "Beacon"].contains(&show.title.as_str()));
        let seasons = repo
            .children(&corpus, &ordered(show.target, "season"))
            .await
            .unwrap();
        assert_eq!(seasons.titles.len(), 1);
        let episodes_in_season = repo
            .children(&corpus, &ordered(seasons.titles[0].target, "episode"))
            .await
            .unwrap();
        assert_eq!(episodes_in_season.titles.len(), 1);
        let first = &episodes_in_season.titles[0];
        assert_eq!(first.title, format!("{} starts", show.title));
        episodes.push(first.target);
    }
    assert_ne!(episodes[0], episodes[1]);
    use ferrex_core::api::types::catalog::{PlaylistAction, PlaylistRule};
    let studio = repo
        .playlists(
            &corpus,
            library,
            &PlaylistAction::Create {
                name: "Studio selections".into(),
                items: vec![],
                rule: Some(PlaylistRule {
                    filter: CatalogFilter {
                        view: "studios".into(),
                        query: "West".into(),
                    },
                    minimum_rating: 0,
                    favorites_only: false,
                    unplayed_only: false,
                }),
            },
        )
        .await
        .unwrap();
    let smart = PlaylistAction::Read {
        list: studio.lists[0].key.clone(),
        cursor: None,
    };
    let initial = repo.playlists(&corpus, library, &smart).await.unwrap();
    assert_eq!(initial.entries.len(), 2);
    assert!(
        initial
            .entries
            .iter()
            .all(|e| episodes.contains(&e.title.target))
    );
    let franchises = repo
        .page(&corpus, &browse(library, "franchises", ""))
        .await
        .unwrap();
    assert_eq!(franchises.entries.len(), 1);
    assert_eq!(
        franchises.entries[0].known_kind(),
        Some(ItemKind::Franchise)
    );
    let id = franchises.entries[0].target;
    let story = repo.children(&corpus, &ordered(id, "story")).await.unwrap();
    assert_eq!(story.titles.len(), 3);
    assert_eq!(story.titles[0].target, episodes[1]);
    assert_eq!(story.titles[1].title, "Crossing");
    assert_eq!(story.titles[2].target, episodes[0]);
    assert_eq!(scan.full(&source).await.unwrap().unchanged, 3);
    assert_eq!(
        repo.children(&corpus, &ordered(id, "story"))
            .await
            .unwrap()
            .entries,
        story.entries
    );

    use ferrex_core::api::types::catalog::{
        QueueAction, QueueOrder, QueueRepeat, QueueResponse,
    };
    let beacon = repo
        .page(&corpus, &browse(library, "series", "Beacon"))
        .await
        .unwrap()
        .entries[0]
        .target;
    let add = |number: u8| {
        let stem = format!("Beacon - {number:02}");
        camera(&root, &format!("{stem}.avi"));
        fs::write(
            root.join(format!("{stem}.ferrex.json")),
            serde_json::json!({
                "series":"Beacon","season":1,"episode":number.to_string()
            })
            .to_string(),
        )
        .unwrap();
    };
    add(3);
    scan.full(&source).await.unwrap();
    approve_changes(&repo, &corpus, library, 1, false).await;
    let gap = repo
        .children(&corpus, &ordered(beacon, "story"))
        .await
        .unwrap();
    assert_eq!(gap.entries.len(), 2);
    assert_eq!(gap.titles[1].gap_from, Some(episodes[0].item));
    let open = OpenRequest {
        target: episodes[0],
        edition: None,
        rendition: None,
        presentation: Presentation::Video,
        outputs: Outputs {
            video: true,
            ..Default::default()
        },
    };
    let lease = repo.open(&corpus, &open).await.unwrap().lease.unwrap().id;
    repo.play_queue(
        &corpus,
        library,
        &QueueAction::Remember {
            id: Uuid::new_v4(),
            lease,
            content: Uuid::new_v4(),
            at: 0,
            sequence: 1,
            repeat: QueueRepeat::Off,
            order: Some(QueueOrder {
                items: gap.titles.iter().map(|t| t.target.item).collect(),
                original: vec![],
            }),
        },
    )
    .await
    .unwrap();
    let QueueResponse::Window(restored) = repo
        .play_queue(&corpus, library, &QueueAction::Latest)
        .await
        .unwrap()
    else {
        panic!("missing restored order")
    };
    assert_eq!(restored.titles[1].gap_from, Some(episodes[0].item));
    add(2);
    scan.full(&source).await.unwrap();
    approve_changes(&repo, &corpus, library, 1, false).await;
    let repaired = repo
        .children(&corpus, &ordered(beacon, "story"))
        .await
        .unwrap();
    assert_eq!(repaired.entries.len(), 3);
    assert!(repaired.titles.iter().all(|r| r.gap_from.is_none()));
    assert_eq!(
        repo.playlists(&corpus, library, &smart)
            .await
            .unwrap()
            .entries
            .len(),
        4
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_soundtrack_follows_both_grants_and_exact_release(
    pool: PgPool,
) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let music = base.join("songs");
    let series = base.join("stories");
    for path in [&music, &series] {
        fs::create_dir(path).unwrap();
    }
    camera(&series, "Harbor - 001.avi");
    let write_credit = |pin: Option<Uuid>| {
        fs::write(series.join("Harbor - 001.ferrex.json"),serde_json::json!({
            "series":"Harbor", "episode":"1","season":1,"title":"Arrival",
            "themes":[{"role":"opening","recording":"harbor-studio","release_track_id":pin}]
        }).to_string()).unwrap();
    };
    write_credit(None);
    let add_song = |name: &str, seconds: u32, id: Uuid| {
        let file = format!("{name}.flac");
        generate(
            &music,
            &file,
            &[
                "-f",
                "lavfi",
                "-i",
                &format!("anullsrc=r=44100:cl=stereo:d={seconds}"),
                "-c:a",
                "flac",
                "-metadata",
                &format!("title={name}"),
                "-metadata",
                "artist=Test Ensemble",
                "-metadata",
                &format!("MUSICBRAINZ_RELEASETRACKID={id}"),
            ],
        );
        fs::write(
            music.join(format!("{file}.ferrex.json")),
            r#"{"recording":"harbor-studio"}"#,
        )
        .unwrap();
    };
    let original = Uuid::new_v4();
    add_song("Original", 2, original);
    let owner = Uuid::new_v4();
    let viewer = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,'owner','Owner'),($2,'viewer','Viewer')")
        .bind(owner).bind(viewer).execute(&pool).await.unwrap();
    let access = PostgresContentAccessRepository::new(pool.clone());
    let repo = PostgresCatalogRepository::new(pool.clone()).with_features(
        CatalogFeatures {
            music: true,
            anime: true,
            ..Default::default()
        },
    );
    let mut libraries = Vec::new();
    for (name, family) in [
        ("songs", LibraryFamily::Music),
        ("stories", LibraryFamily::MixedVideo),
    ] {
        libraries.push(
            repo.register(
                &access.resolve_corpus(owner).await.unwrap(),
                &base,
                &RegisterLibrary {
                    family,
                    name: name.into(),
                    roots: vec![name.into()],
                    watch_for_changes: false,
                },
            )
            .await
            .unwrap()
            .id,
        );
    }
    let (songs, stories) = (libraries[0], libraries[1]);
    sqlx::query("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1").bind(viewer).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)").bind(viewer).bind(stories.0).execute(&pool).await.unwrap();
    let corpus = access.resolve_corpus(owner).await.unwrap();
    let limited = access.resolve_corpus(viewer).await.unwrap();
    let scan = CatalogScanner::new(
        repo.clone(),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );
    let audio = repo.scan_source(&corpus, songs).await.unwrap();
    let video = repo.scan_source(&corpus, stories).await.unwrap();
    assert_eq!(scan.full(&audio).await.unwrap().published, 1);
    assert_eq!(scan.full(&video).await.unwrap().published, 0);
    approve_local_releases(&repo, &corpus, stories, 1).await;
    let target = repo
        .page(&corpus, &browse(stories, "episodes", ""))
        .await
        .unwrap()
        .entries[0]
        .target;
    let themes = repo.detail(&corpus, target).await.unwrap().themes;
    assert_eq!(themes.len(), 1);
    assert_eq!(themes[0].song.target.library, songs);
    assert_eq!(themes[0].role, "opening");
    assert_eq!(themes[0].song.title, "Original");
    assert!(
        repo.detail(&limited, target)
            .await
            .unwrap()
            .themes
            .is_empty()
    );
    let disabled =
        PostgresCatalogRepository::new(pool).with_features(CatalogFeatures {
            anime: true,
            ..Default::default()
        });
    assert!(
        disabled
            .detail(&corpus, target)
            .await
            .unwrap()
            .themes
            .is_empty()
    );
    add_song("Remaster", 3, Uuid::new_v4());
    scan.full(&audio).await.unwrap();
    assert!(
        repo.detail(&corpus, target)
            .await
            .unwrap()
            .themes
            .is_empty()
    );
    write_credit(Some(original));
    scan.full(&video).await.unwrap();
    let pinned = repo.detail(&corpus, target).await.unwrap().themes;
    assert_eq!(pinned.len(), 1);
    assert_eq!(pinned[0].song.target, themes[0].song.target);
    assert!(
        repo.detail(&limited, target)
            .await
            .unwrap()
            .themes
            .is_empty()
    );
}

#[path = "fixtures/catalog_cue_tracks.rs"]
mod catalog_cue_tracks;

#[cfg(target_os = "linux")]
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_verification_follows_in_place_writes(pool: PgPool) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("music");
    fs::create_dir(&root).unwrap();
    generate(
        &root,
        "Proof.wav",
        &[
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=44100:cl=mono:d=1",
            "-c:a",
            "pcm_s16le",
            "-metadata",
            "title=Before",
        ],
    );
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
                name: "Music".into(),
                family: LibraryFamily::Music,
                roots: vec!["music".into()],
                watch_for_changes: false,
            },
        )
        .await
        .unwrap()
        .id;
    let corpus = access.resolve_corpus(account).await.unwrap();
    let source = repo.scan_source(&corpus, library).await.unwrap();
    let scan = CatalogScanner::new(
        repo.clone(),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );
    let path = root.join("Proof.wav");
    let events = std::slice::from_ref(&path);
    let initial = scan.full(&source).await.unwrap();
    assert_eq!(initial.published, 1);
    let page = repo
        .page(&corpus, &browse(library, "songs", ""))
        .await
        .unwrap();
    let target = page.entries[0].target;
    assert_eq!(page.entries[0].title, "Before");
    let directory = root.join("Other");
    fs::create_dir(&directory).unwrap();
    let sibling = directory.join("Another.wav");
    fs::copy(&path, &sibling).unwrap();
    let added = scan
        .changed(&source, std::slice::from_ref(&sibling))
        .await
        .unwrap();
    assert_eq!(added.inspected, 2, "a new file needs a full walk");
    let stamp = fs::metadata(&path).unwrap().modified().unwrap();
    let overwrite = |data: &[u8]| {
        fs::write(&path, data).unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(stamp)
            .unwrap();
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), stamp);
    };
    let mut data = fs::read(&path).unwrap();
    let title = data.windows(6).position(|w| w == b"Before").unwrap();
    data[title..title + 6].copy_from_slice(b"Edited");
    overwrite(&data);
    assert_eq!(scan.full(&source).await.unwrap().unchanged, 2);
    let edit = scan.changed(&source, events).await.unwrap();
    assert_eq!((edit.inspected, edit.published), (1, 1));
    let edited = repo.detail(&corpus, target).await.unwrap();
    assert!(edited.summary.available);
    assert_eq!(edited.summary.title, "Edited");
    assert_eq!(scan.changed(&source, events).await.unwrap().unchanged, 1);

    // One changed sample at the end is enough. A routine scan after
    // quarantine must never restore availability from the old cache.
    let last = data.len() - 2;
    data[last] ^= 1;
    overwrite(&data);
    assert_eq!(scan.changed(&source, events).await.unwrap().quarantined, 1);
    assert_eq!(scan.full(&source).await.unwrap().quarantined, 1);
    let pending = repo.detail(&corpus, target).await.unwrap();
    assert!(!pending.summary.available);
    data[last] ^= 1;
    overwrite(&data);
    assert_eq!(scan.full(&source).await.unwrap().quarantined, 0);
    let restored = repo.detail(&corpus, target).await.unwrap();
    assert!(restored.summary.available);
    assert_eq!(restored.summary.title, "Edited");

    fs::remove_file(&sibling).unwrap();
    let removed = scan.changed(&source, &[sibling]).await.unwrap();
    assert_eq!((removed.inspected, removed.unavailable), (1, 1));
}

/// Use the same revisioned preview as both consoles. Look up the pending
/// IDs deliberately to verify a filename never implies playback.
async fn approve_local_releases(
    repo: &PostgresCatalogRepository,
    corpus: &ferrex_core::domain::content_access::AuthorizedCorpus,
    library: ferrex_core::api::types::catalog::LibraryId,
    count: usize,
) {
    approve_changes(repo, corpus, library, count, true).await;
}

async fn approve_changes(
    repo: &PostgresCatalogRepository,
    corpus: &ferrex_core::domain::content_access::AuthorizedCorpus,
    library: ferrex_core::api::types::catalog::LibraryId,
    count: usize,
    first_scan: bool,
) {
    use ferrex_core::api::types::catalog::*;
    let find = ReviewLocalRequest {
        library: library.0,
        action: ReviewLocal::Awaiting {
            query: String::new(),
            after: None,
        },
    };
    let input = repo.review_local(corpus, &find).await.unwrap().entries;
    assert_eq!(input.len(), count);
    assert!(input.iter().all(|v| v.awaiting_review));
    let revise = |commit| ReviewLocalRequest {
        library: library.0,
        action: ReviewLocal::Revise {
            targets: input.iter().map(|r| r.target.clone()).collect(),
            revision: LocalRevision::Publish,
            commit,
        },
    };
    let preview = repo.review_local(corpus, &revise(false)).await.unwrap();
    assert!(!preview.applied);
    for row in &preview.entries {
        assert!(
            row.proposed
                .as_ref()
                .is_some_and(|v| v.starts_with("Publish"))
        );
        let target = ItemRef {
            library,
            item: ItemId(row.target.id),
        };
        if first_scan {
            assert!(repo.detail(corpus, target).await.is_err());
        }
    }
    assert!(
        !first_scan
            || repo
                .page(corpus, &browse(library, "episodes", ""))
                .await
                .unwrap()
                .entries
                .is_empty()
    );
    assert!(
        repo.review_local(corpus, &revise(true))
            .await
            .unwrap()
            .applied
    );
    assert!(repo.review_local(corpus, &revise(true)).await.is_err());
    assert!(
        repo.review_local(corpus, &find)
            .await
            .unwrap()
            .entries
            .is_empty()
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_review_mixed_selection_is_unlisted_until_every_release_is_checked(
    pool: PgPool,
) {
    use ferrex_core::{
        api::types::catalog::*,
        database::repositories::catalog::CatalogFeatures,
    };
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("animation");
    fs::create_dir(&root).unwrap();
    camera(&root, "Lantern - 01.avi");
    camera(&root, "Lantern - 02.avi");
    let sidecar = root.join("Lantern - 02.ferrex.json");
    fs::write(
        &sidecar,
        r#"{"title":"Proposed","series":"Lantern","episode":"2"}"#,
    )
    .unwrap();
    let viewer = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,'viewer','Viewer')")
        .bind(viewer).execute(&pool).await.unwrap();
    let access = PostgresContentAccessRepository::new(pool.clone());
    let repo = PostgresCatalogRepository::new(pool.clone()).with_features(
        CatalogFeatures {
            anime: true,
            ..Default::default()
        },
    );
    let library = repo
        .register(
            &access.resolve_corpus(viewer).await.unwrap(),
            &base,
            &RegisterLibrary {
                name: "Animation".into(),
                family: LibraryFamily::MixedVideo,
                roots: vec!["animation".into()],
                watch_for_changes: false,
            },
        )
        .await
        .unwrap()
        .id;
    let corpus = access.resolve_corpus(viewer).await.unwrap();
    let source = repo.scan_source(&corpus, library).await.unwrap();
    let scan = CatalogScanner::new(
        repo.clone(),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );
    let report = scan.full(&source).await.unwrap();
    assert_eq!(
        (
            report.inspected,
            report.published,
            report.unchanged,
            report.awaiting_review
        ),
        (2, 0, 0, 2)
    );
    let find = ReviewLocalRequest {
        library: library.0,
        action: ReviewLocal::Awaiting {
            query: "Lantern".into(),
            after: None,
        },
    };
    let first = repo.review_local(&corpus, &find).await.unwrap().entries;
    assert_eq!(first.len(), 2);
    scan.full(&source).await.unwrap();
    assert_eq!(
        first,
        repo.review_local(&corpus, &find).await.unwrap().entries
    );
    let selection = |commit| ReviewLocalRequest {
        library: library.0,
        action: ReviewLocal::Revise {
            targets: first.iter().map(|r| r.target.clone()).collect(),
            revision: LocalRevision::Publish,
            commit,
        },
    };
    assert!(repo.review_local(&corpus, &selection(false)).await.is_ok());
    let missing = root.join(&first[1].filename);
    let saved = root.join("standby");
    fs::rename(&missing, &saved).unwrap();
    assert!(repo.review_local(&corpus, &selection(true)).await.is_err());
    fs::rename(saved, missing).unwrap();
    fs::write(&sidecar,r#"{"title":"Corrected","series":"Lantern","episode":"2","synopsis":"The missing lantern returns."}"#).unwrap();
    // A reviewer can confirm before the watcher notices the edit.
    assert!(repo.review_local(&corpus, &selection(true)).await.is_err());
    scan.changed(&source, &[sidecar]).await.unwrap();
    assert!(repo.review_local(&corpus, &selection(true)).await.is_err());
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM catalog_items WHERE library_id=$1",
    )
    .bind(library.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 0);
    approve_local_releases(&repo, &corpus, library, 2).await;
    let list = repo
        .page(&corpus, &browse(library, "episodes", "Corrected"))
        .await
        .unwrap();
    assert_eq!(list.entries.len(), 1);
    let episode = list.entries[0].target;
    let show = repo
        .page(&corpus, &browse(library, "series", "Lantern"))
        .await
        .unwrap()
        .entries[0]
        .target;
    let visible = repo.detail(&corpus, episode).await.unwrap();
    assert_eq!(
        visible.media.unwrap().anime.unwrap().synopsis.as_deref(),
        Some("The missing lantern returns.")
    );
    sqlx::query("INSERT INTO ferrex.catalog_viewers(account_id,library_id,item_id,hide_episode_titles)
        VALUES($1,$2,$3,true) ON CONFLICT(account_id,library_id,item_id)
        DO UPDATE SET hide_episode_titles=true")
        .bind(viewer).bind(library.0).bind(show.item.0).execute(&pool).await.unwrap();
    let hidden = repo.detail(&corpus, episode).await.unwrap();
    assert!(hidden.media.unwrap().anime.unwrap().synopsis.is_none());
    assert!(!hidden.summary.title.contains("Corrected"));
    sqlx::query(
        "UPDATE ferrex.catalog_viewers SET hide_episode_titles=false
        WHERE account_id=$1 AND library_id=$2 AND item_id=$3",
    )
    .bind(viewer)
    .bind(library.0)
    .bind(show.item.0)
    .execute(&pool)
    .await
    .unwrap();
    let visible = repo.detail(&corpus, episode).await.unwrap();
    assert_eq!(
        visible.media.unwrap().anime.unwrap().synopsis.as_deref(),
        Some("The missing lantern returns.")
    );
    assert_eq!(scan.full(&source).await.unwrap().published, 0);
}

#[path = "fixtures/moves.rs"]
mod moves;

#[path = "fixtures/music_covers.rs"]
mod music_covers;
