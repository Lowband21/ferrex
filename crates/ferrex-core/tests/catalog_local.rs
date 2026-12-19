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
    let folder = list_folder(
        root,
        Path::new(""),
        family,
        &ScannerFileFilterPolicy::default(),
    )
    .await
    .unwrap();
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
