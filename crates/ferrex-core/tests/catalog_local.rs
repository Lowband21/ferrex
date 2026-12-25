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
